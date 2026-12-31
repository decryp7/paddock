//! Which files hold only tests, by how they are built and never by their name.
//!
//! A file holds only tests when it lies in the `tests/` folder of a crate, or when a module of a test build declares it: `#[cfg(test)]
//! mod x;`, or any `mod x;` in a file that itself holds only tests. A file whose declaration isn't found (a list that `build.rs` writes)
//! counts as shipped, and so does one that a feature or a system alone brings (`any(test, feature = "test-support")`, `any(test,
//! target_os = "macos")`), so it is read and not left out.
//! With `all(test, feature = "ts")` it still needs a test build.

use super::super::jsre::rx;
use super::super::lex::rust::{mask, production_lines};
use super::super::util::test_code::needs_test;
use regex::Regex;
use std::collections::BTreeSet;
use std::sync::LazyLock;

static MODULE: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*(?:pub(?:\([a-z: ]+\))?\s+)?mod\s+(\w+)\s*;"));
static INLINE: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*(?:pub(?:\([a-z: ]+\))?\s+)?mod\s+(\w+)\s*\{"));
static PATH: LazyLock<Regex> = LazyLock::new(|| rx(r#"^\s*#\[path\s*=\s*"([^"]+)"\]"#));
/// A condition that can hold without `test`: a feature, or one of several.
static OTHERWISE: LazyLock<Regex> = LazyLock::new(|| rx(r"\bfeature\s*=|\bany\s*\("));

/// Whether `rel` lies in the `tests/` folder of a crate (one below `src/` is a module like any other).
pub fn in_tests_folder(rel: &str) -> bool {
    rel.split('/').take_while(|s| *s != "src").any(|s| s == "tests")
}

/// The files that the module `name`, declared in `parent` inside the modules `inside`, can be: the one of `#[path]`, else the two places of the
/// compiler.
fn places(parent: &str, inside: &[&str], name: &str, path: Option<&str>) -> Vec<String> {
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
    let below = [&[below.as_str()], inside].concat().join("/");
    vec![format!("{below}/{name}.rs"), format!("{below}/{name}/mod.rs")]
}

/// The modules that stand around line `at` in this file, `mod a { mod b { .. } }`, from the outside.
fn around<'a>(masked: &[&'a str], at: usize) -> Vec<&'a str> {
    let mut open: Vec<Option<&str>> = Vec::new();
    for line in &masked[..at] {
        let mut name = INLINE.captures(line).and_then(|c| c.get(1)).map(|m| m.as_str());
        for c in line.chars() {
            match c {
                '{' => open.push(name.take()),
                '}' => drop(open.pop()),
                _ => {}
            }
        }
    }
    open.into_iter().flatten().collect()
}

/// Whether the module that line `at` declares needs a test build, whatever features there are.
fn only_with_test(raw: &[&str], masked: &[&str], at: usize) -> bool {
    let mut item: Vec<&str> = above(raw, masked, at).collect();
    item.reverse();
    item.push(raw[at]);
    // conformance: dropped-error — what does not parse is no such item, and the file then counts as shipped
    syn::parse_str::<syn::ItemMod>(&item.join("\n")).is_ok_and(|item| needs_test(&item.attrs))
}

/// What stands directly above line `i`, the item's attributes and comments: as written, from the item up.
fn above<'a>(raw: &'a [&'a str], masked: &'a [&'a str], i: usize) -> impl Iterator<Item = &'a str> {
    let ends_an_item = |l: &str| l.trim_end().ends_with([';', '{', '}']);
    (0..i)
        .rev()
        .take_while(move |&at| !raw[at].trim().is_empty() && !ends_an_item(masked[at]))
        .map(|at| raw[at])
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
        let masked: Vec<&str> = masked.split('\n').collect();
        for (i, line) in masked.iter().enumerate() {
            let Some(name) = MODULE.captures(line).and_then(|c| c.get(1)) else {
                continue;
            };
            let path = above(&raw, &masked, i).find_map(|l| PATH.captures(l));
            let path = path.as_ref().and_then(|c| c.get(1)).map(|p| p.as_str());
            // With a feature or a choice in the condition a build for users can hold it too, unless it asks for `test` all the same.
            let otherwise = above(&raw, &masked, i).any(|l| OTHERWISE.is_match(l)) && !only_with_test(&raw, &masked, i);
            let for_tests = shipped.get(i).is_some_and(|l| l.trim().is_empty()) && !otherwise;
            declared.push((*parent, places(parent, &around(&masked, i), name.as_str(), path), for_tests));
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
    // One that shipped code declares too is shipped, and so is what that one declares.
    loop {
        let before = found.len();
        for (parent, children, for_tests) in &declared {
            if !for_tests && !found.contains(*parent) && !in_tests_folder(parent) {
                found.retain(|f| !children.contains(f));
            }
        }
        if found.len() == before {
            break found;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_a_test_by_its_declaration_and_not_by_its_name() {
        let files = [
            (
                "a/src/lib.rs",
                "pub mod setup_tests;\n#[cfg(test)]\nmod tests;\nmod big;\n#[cfg(all(test, unix))]\nmod fake;\n#[cfg(all(test, feature = \"ts\"))]\nmod ts;\n#[cfg(all(\n    feature = \"ts\",\n    test,\n))]\nmod wide;\n",
            ),
            (
                "a/src/big.rs",
                "#[cfg(test)]\n#[path = \"big_tests.rs\"]\nmod tests;\nmod both;\n#[cfg(test)]\nmod seen {\n    mod inner;\n}\nmod own {\n    fn f() {}\n    pub mod deep {\n        mod part;\n    }\n}\n",
            ),
            ("a/src/big/own/deep/part.rs", "#[cfg(test)]\nmod checks;\n"),
            (
                "a/src/tests.rs",
                "mod deep;\n#[path = \"../shared/x.rs\"]\n#[allow(dead_code)]\nmod x;\n#[path = \"../shared/both.rs\"]\nmod both;\n",
            ),
            ("a/src/tests/deep.rs", "mod deeper;\n"),
            // Read before the shipped file that declares it.
            ("a/shared/both.rs", "mod inner;\n#[cfg(test)]\nmod checks;\n"),
            (
                "a/src/setup_tests.rs",
                "mod part;\n// mod gone;\n#[path = \"../shared/both.rs\"]\n// why it is shared\n#[allow(dead_code)]\npub mod both;\n#[cfg(any(test, feature = \"test-support\"))]\npub mod support;\n#[cfg(any(target_os = \"macos\", test))]\npub mod launchd;\n#[cfg(all(test, any(unix, windows)))]\nmod systems;\n",
            ),
        ];
        let got = only_in_a_test_build(&files);
        for (file, test) in [
            ("a/src/setup_tests.rs", false),
            ("a/src/setup_tests/part.rs", false),
            ("a/src/big.rs", false),
            ("a/src/big/both.rs", false),
            ("a/src/tests.rs", true),
            ("a/src/fake.rs", true),
            ("a/src/ts.rs", true),
            ("a/src/wide.rs", true),
            ("a/src/big/seen/inner.rs", true),
            ("a/src/big/inner.rs", false),
            ("a/src/big/own/deep/part.rs", false),
            ("a/src/big/own/deep/part/checks.rs", true),
            ("a/src/big_tests.rs", true),
            ("a/src/tests/deep.rs", true),
            ("a/src/tests/deep/deeper.rs", true),
            ("a/shared/x.rs", true),
            ("a/shared/both.rs", false),
            ("a/shared/both/inner.rs", false),
            ("a/shared/both/checks.rs", true),
            ("a/src/setup_tests/support.rs", false),
            ("a/src/setup_tests/launchd.rs", false),
            ("a/src/setup_tests/systems.rs", true),
            ("a/src/nobody_declares_me_tests.rs", false),
        ] {
            assert_eq!(got.contains(file), test, "{file}: {got:?}");
        }
        assert!(in_tests_folder("a/tests/it/x.rs") && !in_tests_folder("a/src/tests/x.rs"));
    }
}
