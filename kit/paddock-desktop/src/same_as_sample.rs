//! Whether a program uses all of the kit that the sample uses. The sample shows every part of the kit, and it works in no program by itself: each
//! one has to be started, and one that nobody starts is missed by nobody. A test of the program calls [`check`].
//!
//! It reads the sources as text. What a macro makes isn't seen.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const KIT: &str = "paddock_desktop::";

/// Whether the program whose sources are in `source` uses every name of the kit that the sample uses, or leaves it out for a reason that stands
/// in `left_out`: `("dock", "why")` for a whole module, `("notices::List", "why")` for one name.
///
/// # Errors
/// What it misses, what is left out for no reason any more, or that there was nothing to look at.
pub fn check(source: &Path, left_out: &[(&str, &str)]) -> Result<(), String> {
    let sample = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../sample/src");
    compare(&names_in(&sample)?, &names_in(source)?, left_out)
}

fn compare(sample: &BTreeSet<String>, program: &BTreeSet<String>, left_out: &[(&str, &str)]) -> Result<(), String> {
    let missed: Vec<_> = sample.difference(program).collect();
    let covers = |out: &str, name: &str| name.strip_prefix(out).is_some_and(|rest| rest.is_empty() || rest.starts_with("::"));
    let mut faults = Vec::new();
    for name in &missed {
        if !left_out.iter().any(|(out, why)| covers(out, name) && !why.is_empty()) {
            faults.push(format!(
                "the sample uses {KIT}{name}, and this program doesn't: use it, or say why not"
            ));
        }
    }
    for (out, _) in left_out {
        if !missed.iter().any(|name| covers(out, name)) {
            faults.push(format!("{out} is left out for nothing: the program uses it, or the sample doesn't"));
        }
    }
    if faults.is_empty() { Ok(()) } else { Err(faults.join("\n")) }
}

/// Every name of the kit in the sources below `folder`, without those of its tests.
fn names_in(folder: &Path) -> Result<BTreeSet<String>, String> {
    let mut files = Vec::new();
    read(folder, &mut files)?;
    let only_tests: Vec<PathBuf> = files.iter().flat_map(|(path, text)| test_files(path, text)).collect();
    let is_test = |path: &Path| only_tests.iter().any(|test| path.with_extension("").starts_with(test));
    let names: BTreeSet<_> = files
        .iter()
        .filter(|(path, _)| !is_test(path))
        .flat_map(|(_, text)| names(text))
        .collect();
    if names.is_empty() {
        return Err(format!(
            "no use of the kit was found in {} files of {}",
            files.len(),
            folder.display()
        ));
    }
    Ok(names)
}

fn read(folder: &Path, files: &mut Vec<(PathBuf, String)>) -> Result<(), String> {
    let not = |e: std::io::Error| format!("{} can't be read: {e}", folder.display());
    for entry in std::fs::read_dir(folder).map_err(not)? {
        let path = entry.map_err(not)?.path();
        if path.is_dir() {
            read(&path, files)?;
        } else if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{} can't be read: {e}", path.display()))?;
            files.push((path, without_comments(&text)));
        }
    }
    Ok(())
}

fn without_comments(text: &str) -> String {
    let code = |line: &str| line.split_once("//").map_or(line, |(code, _)| code).to_owned() + "\n";
    text.lines().map(code).collect()
}

/// What follows each `#[cfg(test)]`, from `mod` on.
fn after_test_marks(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.match_indices("#[cfg(test)]").filter_map(|(at, mark)| {
        let rest = text[at + mark.len()..].trim_start().trim_start_matches("pub(crate) ");
        Some((at, rest.strip_prefix("mod ")?))
    })
}

/// The files that belong to the tests alone, as the source `text` in `path` declares them: without `.rs`, and each also a folder.
fn test_files(path: &Path, text: &str) -> Vec<PathBuf> {
    let root = path
        .file_stem()
        .is_some_and(|stem| ["lib", "main", "mod"].iter().any(|root| stem == *root));
    let beside = if root { path.with_file_name("") } else { path.with_extension("") };
    let names = after_test_marks(text).filter_map(|(_, module)| Some(module.split_once(';')?.0));
    names
        .filter(|name| name.chars().all(is_word))
        .map(|name| beside.join(name))
        .collect()
}

/// The names of the kit in one file: those it brings in, and those it takes from a module that it brought in.
fn names(text: &str) -> BTreeSet<String> {
    // Tests that stand in the file are its end.
    let end = after_test_marks(text).find(|(_, module)| module.trim_start_matches(is_word).trim_start().starts_with('{'));
    let text = &text[..end.map_or(text.len(), |(at, _)| at)];
    let mut all = BTreeSet::new();
    for (at, _) in text.match_indices(KIT).filter(|(at, _)| begins_a_word(text, *at)) {
        let mut paths = Vec::new();
        paths_of(&text[at + KIT.len()..], "", &mut paths);
        for path in paths {
            let module = path.rsplit("::").next().unwrap_or(&path);
            if module.starts_with(char::is_lowercase) {
                let taken = format!("{module}::");
                let uses = text.match_indices(&taken).filter(|(at, _)| begins_a_word(text, *at));
                let words = uses.map(|(at, _)| word(&text[at + taken.len()..])).filter(|word| !word.is_empty());
                all.extend(words.map(|word| format!("{path}::{word}")));
            }
            // Each module on the way is used too.
            all.extend(path.match_indices("::").map(|(end, _)| path[..end].to_owned()));
            all.insert(path);
        }
    }
    all
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn word(text: &str) -> &str {
    &text[..text.find(|c| !is_word(c)).unwrap_or(text.len())]
}

/// Not `other_module::` and not `crate::module::`, which is the program's own.
fn begins_a_word(text: &str, at: usize) -> bool {
    !text[..at].ends_with(|c| is_word(c) || c == ':')
}

/// Reads `a::{self, b::C}` into `a` and `a::b::C`. Gives what comes after it.
fn paths_of<'a>(text: &'a str, before: &str, paths: &mut Vec<String>) -> &'a str {
    let text = text.trim_start();
    if let Some(mut rest) = text.strip_prefix('{') {
        loop {
            rest = rest.trim_start_matches(|c: char| c == ',' || c.is_whitespace());
            if rest.is_empty() || rest.starts_with('}') {
                return rest.strip_prefix('}').unwrap_or(rest);
            }
            let next = paths_of(rest, before, paths);
            // Another name for it, or something this can't read: on to the next one.
            rest = next.find([',', '}']).map_or("", |end| &next[end..]);
        }
    }
    let name = word(text);
    let rest = &text[name.len()..];
    let path = match (before, name) {
        ("", name) => name.to_owned(),
        (before, "self" | "") => before.to_owned(),
        (before, name) => format!("{before}::{name}"),
    };
    if let Some(deeper) = rest.strip_prefix("::") {
        return paths_of(deeper, &path, paths);
    }
    if !path.is_empty() {
        paths.push(path);
    }
    rest
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn the_names_of_the_kit_are_read_from_a_source() {
        let text = "use paddock_desktop::dock::{self, Area, tabs::{Tab, Row as Line}};\nuse paddock_desktop::{login, menus::Menu};\n\
            fn f() { dock::start(); login::section(); crate::dock::own(); my_dock::other(); paddock_desktop::save::save(x); }\n\
            #[cfg(test)]\nmod tests { fn t() { dock::only_in_a_test(); } }";
        let wanted = [
            "dock",
            "dock::Area",
            "dock::start",
            "dock::tabs",
            "dock::tabs::Row",
            "dock::tabs::Tab",
            "login",
            "login::section",
            "menus",
            "menus::Menu",
            "save",
            "save::save",
        ];
        assert_eq!(names(text), set(&wanted));
        assert_eq!(names(&without_comments("// use paddock_desktop::dock::start;")), set(&[]));
    }

    /// A file is no test because a test elsewhere has its name.
    #[test]
    fn only_the_files_of_tests_are_left_out() {
        let folder = paddock_testkit::tempdir();
        let write = |name: &str, text: &str| {
            let path = folder.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("lib.rs", "mod page;\n#[cfg(test)]\npub(crate) mod rig;\nmod table;");
        write("rig.rs", "use paddock_desktop::a;");
        write("rig/deeper.rs", "use paddock_desktop::b;");
        write("table.rs", "use paddock_desktop::table;");
        write("page/mod.rs", "#[cfg(test)]\nmod tests;");
        write("page/tests.rs", "use paddock_desktop::c;");
        write("page/list.rs", "use paddock_desktop::list;\n#[cfg(test)]\nmod table;");
        write("page/list/table.rs", "use paddock_desktop::d;");
        assert_eq!(names_in(folder.path()), Ok(set(&["list", "table"])));
    }

    #[test]
    fn what_is_missed_needs_a_reason_and_a_reason_needs_something_missed() {
        let (sample, program) = (set(&["dock", "dock::start", "updates::start"]), set(&["updates::start"]));
        let says = |program: &BTreeSet<String>, left_out: &[(&str, &str)]| compare(&sample, program, left_out).unwrap_err();
        assert_eq!(compare(&sample, &program, &[("dock", "it has no panels")]), Ok(()));
        assert!(says(&program, &[]).contains("dock::start, and this program doesn't"));
        assert!(says(&program, &[("dock", "")]).contains("dock::start"), "a reason that isn't there");
        assert!(says(&program, &[("doc", "another one")]).contains("dock::start"));
        let only_the_dock = set(&["dock"]);
        assert!(says(&only_the_dock, &[("dock", "it has no panels")]).contains("updates::start"));
        assert!(says(&sample, &[("dock", "it has no panels")]).contains("left out for nothing"));
    }

    /// The real sources are found and read. An empty folder is no answer.
    #[test]
    fn the_sample_uses_all_that_it_uses_and_an_empty_program_is_refused() {
        let kit = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert_eq!(check(&kit.join("../sample/src"), &[]), Ok(()));
        let found = names_in(&kit.join("../sample/src")).unwrap();
        for hook in [
            "updates::start",
            "about::news_after_update",
            "removal::start",
            "notices::List",
            "safe_mode::command",
        ] {
            assert!(found.contains(hook), "{hook}: {found:?}");
        }
        let empty = paddock_testkit::tempdir();
        assert!(check(empty.path(), &[]).unwrap_err().contains("0 files"));
        assert!(check(&empty.path().join("gone"), &[]).unwrap_err().contains("can't be read"));
    }
}
