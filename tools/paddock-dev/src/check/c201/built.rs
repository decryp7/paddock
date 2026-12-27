//! Which files hold only tests, by how they are built and never by their name: `ci_setup_windows_tests.rs` is shipped code.
//!
//! A file holds only tests when it lies in the `tests/` folder of a crate, or when a module of a test build declares it: `#[cfg(test)]
//! mod x;`, or any `mod x;` in a file that itself holds only tests. A file whose declaration isn't found (a list that `build.rs` writes, a
//! module inside a module) counts as shipped, so it is read and not left out.

use super::super::jsre::rx;
use super::super::lex::rust::{mask, production_lines};
use regex::Regex;
use std::collections::BTreeSet;
use std::sync::LazyLock;

static MODULE: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*(?:pub(?:\([a-z: ]+\))?\s+)?mod\s+(\w+)\s*;"));
static PATH: LazyLock<Regex> = LazyLock::new(|| rx(r#"^\s*#\[path\s*=\s*"([^"]+)"\]"#));

/// Whether `rel` lies in the `tests/` folder of a crate (one below `src/` is a module like any other).
pub fn in_tests_folder(rel: &str) -> bool {
    rel.split('/').take_while(|s| *s != "src").any(|s| s == "tests")
}

/// The files that the module `name`, declared in `parent`, can be: the one of `#[path]`, else the two places of the compiler.
fn places(parent: &str, name: &str, path: Option<&str>) -> Vec<String> {
    let (dir, file) = parent.rsplit_once('/').unwrap_or(("", parent));
    if let Some(path) = path {
        let mut parts: Vec<&str> = dir.split('/').collect();
        for part in path.split('/') {
            match part {
                "." => {}
                ".." => drop(parts.pop()),
                part => parts.push(part),
            }
        }
        return vec![parts.join("/")];
    }
    let stem = file.trim_end_matches(".rs");
    let below = if matches!(stem, "mod" | "lib" | "main") {
        dir.to_string()
    } else {
        format!("{dir}/{stem}")
    };
    vec![format!("{below}/{name}.rs"), format!("{below}/{name}/mod.rs")]
}

/// Of `files` (path and text) those that a build for users never holds, by a module's `#[cfg(test)]`.
pub fn only_in_a_test_build(files: &[(&str, &str)]) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    // Every declaration: who declares, what it can be, and whether the line itself is only there for tests.
    let mut declared = Vec::new();
    for (parent, text) in files {
        if !text.lines().any(|l| MODULE.is_match(l)) {
            continue;
        }
        let masked = mask(text);
        let shipped = production_lines(text);
        let raw: Vec<&str> = text.split('\n').collect();
        for (i, line) in masked.split('\n').enumerate() {
            let Some(name) = MODULE.captures(line).and_then(|c| c.get(1)) else {
                continue;
            };
            let path = i.checked_sub(1).and_then(|above| PATH.captures(raw[above]));
            let path = path.as_ref().and_then(|c| c.get(1)).map(|p| p.as_str());
            let for_tests = shipped.get(i).is_some_and(|l| l.trim().is_empty());
            declared.push((*parent, places(parent, name.as_str(), path), for_tests));
        }
    }
    loop {
        let before = found.len();
        for (parent, children, for_tests) in &declared {
            if *for_tests || found.contains(*parent) {
                found.extend(children.iter().cloned());
            }
        }
        if found.len() == before {
            break;
        }
    }
    // One that shipped code declares too is shipped.
    for (parent, children, for_tests) in &declared {
        if !for_tests && !found.contains(*parent) && !in_tests_folder(parent) {
            children.iter().for_each(|c| {
                found.remove(c);
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_a_test_by_its_declaration_and_not_by_its_name() {
        let files = [
            (
                "a/src/lib.rs",
                "pub mod setup_tests;\n#[cfg(test)]\nmod tests;\nmod big;\n#[cfg(all(test, unix))]\nmod fake;\n",
            ),
            (
                "a/src/big.rs",
                "#[cfg(test)]\n#[path = \"big_tests.rs\"]\nmod tests;\nmod both;\n#[cfg(test)]\nmod seen {\n    mod inner;\n}\n",
            ),
            ("a/src/tests.rs", "mod deep;\n#[path = \"../shared/x.rs\"]\nmod x;\n"),
            ("a/src/tests/deep.rs", "mod deeper;\n"),
            ("a/src/setup_tests.rs", "mod part;\n// mod gone;\n"),
        ];
        let got = only_in_a_test_build(&files);
        for (file, test) in [
            ("a/src/setup_tests.rs", false),
            ("a/src/setup_tests/part.rs", false),
            ("a/src/big.rs", false),
            ("a/src/big/both.rs", false),
            ("a/src/tests.rs", true),
            ("a/src/fake.rs", true),
            ("a/src/big_tests.rs", true),
            ("a/src/tests/deep.rs", true),
            ("a/src/tests/deep/deeper.rs", true),
            ("a/shared/x.rs", true),
            ("a/src/nobody_declares_me_tests.rs", false),
        ] {
            assert_eq!(got.contains(file), test, "{file}: {got:?}");
        }
        assert!(in_tests_folder("a/tests/it/x.rs") && !in_tests_folder("a/src/tests/x.rs"));
    }
}
