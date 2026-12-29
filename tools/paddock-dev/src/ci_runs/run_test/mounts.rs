//! Where a file that `#[path = ".."]` brings in stands in the module tree. `runs/here_tests.rs` holds the tests `runs::here::tests::..`: its
//! name says something else, and a filter made from it takes no test at all.
//!
//! Not followed: a module that a file brought in this way takes from beside itself. It is named by where it lies, and so is a file that two
//! places bring in; nextest's list then says that no system built its tests, which is never green. For what may run on the user's Mac that is
//! not enough, because another file can have the name: `clean_up.rs` closes every place that such a line names, with all below it.

use super::new::by_path;
use crate::git::Git;
use paddock_repo_graph::join_normalized;
use proc_macro2::{TokenStream, TokenTree};
use std::collections::{BTreeMap, BTreeSet};

/// The files that a `#[path]` brings in, at one commit, each with the places that do so.
#[derive(Debug, Default)]
pub(super) struct Mounts {
    by_file: BTreeMap<String, Vec<Mount>>,
    /// The files that bring in others, nobody knows where.
    unknown: BTreeSet<String>,
}

/// One such place.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Mount {
    /// The file that holds the `mod` line.
    by: String,
    /// The modules from that file down to the one that the line declares.
    modules: Vec<String>,
}

impl Mounts {
    /// Those of the whole tree at `rev`. Of a file with a line that can't be followed a warning says so, and [`Mounts::unknown`] has it.
    pub(super) fn read(git: &Git<'_>, rev: &str) -> Result<Mounts, String> {
        let ask = [
            "grep",
            "-z",
            "-l",
            "--full-name",
            "-E",
            "-e",
            "path *= *(r#*)?\"[^\"]*\\.rs\"",
            rev,
            "--",
            ":(top)*.rs",
        ];
        let listed = String::from_utf8(git.bytes_or_none(&ask)?).map_err(|_| "git grep printed a path that is not UTF-8".to_string())?;
        let mut all = Mounts::default();
        for file in listed.split_terminator('\0') {
            let at_rev = file.strip_prefix(rev).and_then(|f| f.strip_prefix(':'));
            let file = at_rev.ok_or_else(|| format!("git grep printed {file:?}, which names no file of {rev}"))?;
            let text = git.text_at(rev, file)?.ok_or_else(|| format!("{file} is not in {rev}"))?;
            let what = format!("where the files stand that {file} brings in is not known");
            if crate::log_text::or_warn(all.add(file, &text), &what).is_none() {
                all.unknown.insert(file.to_string());
            }
        }
        Ok(all)
    }

    fn add(&mut self, by: &str, text: &str) -> Result<(), String> {
        let file = syn::parse_file(text).map_err(|e| format!("{by} does not parse as Rust: {e}"))?;
        let followed = self.walk(by, &file.items, &[]);
        let tokens: TokenStream = text.parse().map_err(|e| format!("{by} is no Rust: {e}"))?;
        match path_lines(tokens).checked_sub(followed) {
            Some(0) => Ok(()),
            _ => Err(format!("{by} has a `#[path]` in a macro or in the body of a function")),
        }
    }

    /// `inside`: the inline modules around `items`. For a line in one of them the path counts from the folder that these modules have. The answer
    /// is how many lines it saw.
    fn walk(&mut self, by: &str, items: &[syn::Item], inside: &[String]) -> usize {
        let mut lines = 0;
        let (dir, name) = by.rsplit_once('/').unwrap_or(("", by));
        let own = (!inside.is_empty() && !matches!(name, "mod.rs" | "lib.rs" | "main.rs")).then(|| name.trim_end_matches(".rs"));
        let folder: Vec<&str> = own.into_iter().chain(inside.iter().map(String::as_str)).collect();
        for item in items {
            let syn::Item::Mod(m) = item else { continue };
            let modules = [inside, &[m.ident.to_string()]].concat();
            lines += m.attrs.iter().filter_map(path_of).count();
            if let Some((_, items)) = &m.content {
                lines += self.walk(by, items, &modules);
            } else if let Some(target) = m
                .attrs
                .iter()
                .find_map(path_of)
                .and_then(|p| join_normalized(dir, &[&folder[..], &[p.as_str()]].concat().join("/")))
            {
                let by = by.to_string();
                self.by_file.entry(target).or_default().push(Mount { by, modules });
            }
        }
        lines
    }

    /// The one place that brings `file` in.
    fn only(&self, file: &str) -> Option<&Mount> {
        self.by_file.get(file).filter(|all| all.len() == 1).and_then(|all| all.first())
    }

    /// The file above `path` that a `#[path]` names, and the modules from there down to `path`.
    fn above(&self, path: &str) -> Option<(&str, Vec<String>)> {
        // A folder whose `mod.rs` is brought in takes its files with it.
        let with_its_folder = |(at, _): (usize, &str)| {
            let mount = self.only(&format!("{}/mod.rs", &path[..at]))?;
            let rest = path[at..].trim_end_matches(".rs").trim_end_matches("/mod");
            let rest = rest.split('/').filter(|m| !m.is_empty()).map(str::to_string);
            Some((mount, mount.modules.iter().cloned().chain(rest).collect()))
        };
        let itself = self.only(path).map(|m| (m, m.modules.clone()));
        itself
            .or_else(|| path.match_indices('/').rev().find_map(with_its_folder))
            .map(|(m, modules)| (m.by.as_str(), modules))
    }

    /// Every file that a line brings in.
    pub(super) fn files(&self) -> impl Iterator<Item = &str> {
        self.by_file.keys().map(String::as_str)
    }

    /// The files that bring in others, nobody knows where.
    pub(super) fn unknown(&self) -> impl Iterator<Item = &str> {
        self.unknown.iter().map(String::as_str)
    }

    /// The files that bring `path` in, itself or as part of a folder.
    pub(super) fn holders(&self, path: &str) -> Vec<&str> {
        let folders = path.match_indices('/').rev().map(|(at, _)| format!("{}/mod.rs", &path[..at]));
        let lines = std::iter::once(path.to_string())
            .chain(folders)
            .find_map(|file| self.by_file.get(&file));
        lines.into_iter().flatten().map(|m| m.by.as_str()).collect()
    }

    /// Where the tests of `path` run: the workspace's folder, the test binary's id and the file's module path; `None` for a file that is no
    /// unit or integration test source.
    pub(super) fn locate(&self, git: &Git<'_>, rev: &str, path: &str) -> Result<Option<Place>, String> {
        self.place(git, rev, path, &mut BTreeSet::new())
    }

    fn place(&self, git: &Git<'_>, rev: &str, path: &str, seen: &mut BTreeSet<String>) -> Result<Option<Place>, String> {
        if !seen.insert(path.to_string()) {
            return Err(format!("{path}: its `#[path]` lines lead back to it"));
        }
        let by_line = match self.above(path) {
            Some((by, modules)) => self.place(git, rev, by, seen)?.map(|at| below(at, &modules)),
            None => None,
        };
        Ok(by_line.or(by_path(git, rev, path)?))
    }

    /// Every place that the tests of `path` may have: where the file lies, and each line that brings it in.
    pub(super) fn names(&self, git: &Git<'_>, rev: &str, path: &str) -> Result<BTreeSet<Place>, String> {
        let mut all = BTreeSet::from_iter(by_path(git, rev, path)?);
        all.extend(self.locate(git, rev, path)?);
        for m in self.by_file.get(path).into_iter().flatten() {
            all.extend(self.locate(git, rev, &m.by)?.map(|at| below(at, &m.modules)));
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

/// How many attributes with a `path` stand in the text, wherever they are.
fn path_lines(tokens: TokenStream) -> usize {
    let mut all = 0;
    let mut hash = false;
    for token in tokens {
        if let TokenTree::Group(g) = &token {
            all += if hash {
                usize::from(says_path(g.stream()))
            } else {
                path_lines(g.stream())
            };
        }
        hash = matches!(&token, TokenTree::Punct(p) if p.as_char() == '#');
    }
    all
}

/// Whether `path = ".."` stands in this attribute, also inside a `cfg_attr`.
fn says_path(attribute: TokenStream) -> bool {
    let all: Vec<TokenTree> = attribute.into_iter().collect();
    let here = |w: &[TokenTree]| matches!(w, [TokenTree::Ident(i), TokenTree::Punct(p), TokenTree::Literal(_)] if i == "path" && p.as_char() == '=');
    all.windows(3).any(here) || all.iter().any(|t| matches!(t, TokenTree::Group(g) if says_path(g.stream())))
}

/// The value of a `path`, also of one that holds only on some systems (`cfg_attr`).
fn path_of(a: &syn::Attribute) -> Option<String> {
    let of = |m: &syn::Meta| match m {
        syn::Meta::NameValue(syn::MetaNameValue {
            path,
            value: syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }),
            ..
        }) if path.is_ident("path") => Some(s.value()),
        _ => None,
    };
    if !a.path().is_ident("cfg_attr") {
        return of(&a.meta);
    }
    let every = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated;
    a.parse_args_with(every).ok()?.iter().skip(1).find_map(of)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn above<'a>(m: &'a Mounts, path: &str) -> Option<(&'a str, String)> {
        m.above(path).map(|(by, modules)| (by, modules.join("::")))
    }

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

    #[test]
    fn a_path_counts_from_the_folder_of_the_file_and_of_the_modules_around_the_line() {
        let mut m = Mounts::default();
        let text = "#[path = \"x_tests.rs\"]\nmod tests;\n#[path = \"os/mod.rs\"]\nmod system;\nmod inner {\n    #[path = \"deep.rs\"]\n    mod a;\n}\n\
                    #[path = \"../../../out.rs\"]\nmod out;\n#[cfg_attr(unix, path = \"u.rs\")]\nmod sys;\n";
        m.add("a/src/x.rs", text).unwrap();
        m.add("b/src/lib.rs", text).unwrap();
        assert_eq!(above(&m, "a/src/x_tests.rs"), Some(("a/src/x.rs", "tests".into())));
        assert_eq!(above(&m, "a/src/os/mod.rs"), Some(("a/src/x.rs", "system".into())));
        assert_eq!(above(&m, "a/src/os/far/one.rs"), Some(("a/src/x.rs", "system::far::one".into())));
        assert_eq!(above(&m, "a/src/os/far/mod.rs"), Some(("a/src/x.rs", "system::far".into())));
        assert_eq!(above(&m, "a/src/x/inner/deep.rs"), Some(("a/src/x.rs", "inner::a".into())));
        assert_eq!(above(&m, "b/src/inner/deep.rs"), Some(("b/src/lib.rs", "inner::a".into())));
        assert_eq!(above(&m, "a/src/u.rs"), Some(("a/src/x.rs", "sys".into())));
        assert_eq!(above(&m, "a/src/x.rs"), None);
        assert_eq!(m.by_file.len(), 8, "a path out of the repository names no file: {m:?}");
    }

    #[test]
    fn a_line_that_the_walk_does_not_reach_is_said_and_another_word_path_is_none() {
        let of = |text: &str| Mounts::default().add("a/src/x.rs", text);
        for hidden in [
            "cfg_select! { unix => { #[path = \"u.rs\"] mod os; } _ => { mod os; } }",
            "fn f() { #[path = r\"u.rs\"] mod os; }",
            "#[path = \"y.rs\"] mod y; m!(#[cfg_attr(unix, path = \"u.rs\")] mod os;);",
        ] {
            assert!(of(hidden).unwrap_err().contains("in a macro"), "{hidden}");
        }
        let all = "#[path = r#\"u.rs\"#] mod os; #[serde(rename = \"path\")] struct A; fn f() { path = \"u.rs\"; }";
        of(all).unwrap();
    }

    #[test]
    fn a_file_that_two_places_bring_in_is_named_by_where_it_lies() {
        let mut m = Mounts::default();
        for by in ["a/tests/one.rs", "a/tests/two.rs"] {
            m.add(by, "#[path = \"common/mod.rs\"]\nmod common;").unwrap();
        }
        assert_eq!(above(&m, "a/tests/common/mod.rs"), None);
        assert_eq!(above(&m, "a/tests/common/deep.rs"), None);
        for file in ["mod.rs", "deep.rs"] {
            let holders = m.holders(&format!("a/tests/common/{file}"));
            assert_eq!(holders, ["a/tests/one.rs", "a/tests/two.rs"], "{file}");
        }
        assert!(m.holders("a/tests/one.rs").is_empty());
    }

    #[test]
    fn lines_that_lead_back_are_an_error_and_not_an_endless_walk() {
        let mut m = Mounts::default();
        m.add("a.rs", "#[path = \"b.rs\"]\nmod b;").unwrap();
        m.add("b.rs", "#[path = \"a.rs\"]\nmod a;").unwrap();
        let git = Git::new(std::path::Path::new("."));
        assert!(m.locate(&git, "HEAD", "a.rs").unwrap_err().contains("lead back"));
    }
}
