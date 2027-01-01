//! Which tests start first, and that the format is checked on Linux only (roadmap 1935).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::workflow_steps::{parse, root, workflows};
use regex::Regex;
use std::path::{Path, PathBuf};

fn ci() -> String {
    let found = workflows().into_iter().find(|(name, _)| name == "ci.yml");
    found.expect("ci.yml is there").1
}

/// The steps that check the format and may run on more than Linux, as `job: step`, and how many such checks there are.
fn format_off_linux(text: &str) -> (Vec<String>, usize) {
    let doc = parse(text);
    let (mut off, mut all) = (Vec::new(), 0);
    for (name, job) in doc["jobs"].as_hash().unwrap() {
        let only_linux = job["runs-on"].as_str() == Some("ubuntu-latest");
        for step in job["steps"].as_vec().into_iter().flatten() {
            let Some(run) = step["run"].as_str().filter(|r| r.split_whitespace().any(|w| w == "fmt")) else {
                continue;
            };
            all += 1;
            if !only_linux && !step["if"].as_str().is_some_and(|i| i.contains("&& runner.os == 'Linux' &&")) {
                off.push(format!("{}: {run}", name.as_str().unwrap_or("?")));
            }
        }
    }
    (off, all)
}

#[test]
fn the_format_is_checked_once_and_on_linux() {
    let real = ci();
    let (off, all) = format_off_linux(&real);
    assert_eq!(off, Vec::<String>::new());
    assert!(all >= 3, "the tool, the kit and the crates are checked: {all}");
    let broken = real.replace("runner.os == 'Linux' && !matrix.filter", "!matrix.filter");
    assert_ne!(broken, real);
    assert_eq!(format_off_linux(&broken).0.len(), 2, "the control");
}

/// A source file of a workspace: where it stands below the workspace, and its text.
type Source = (PathBuf, String);

/// Whether this file holds the test `path`, as nextest writes it: the last name is a function in it, and the modules before that are the
/// file's own place and then modules written inside it. Which crate the file belongs to is not looked at.
fn holds((place, text): &Source, path: &str) -> bool {
    let mut modules: Vec<&str> = path.split("::").collect();
    let function = modules.pop().unwrap_or_default();
    let parts: Vec<String> = place.with_extension("").iter().map(|p| p.to_string_lossy().into_owned()).collect();
    let root = parts.iter().rposition(|p| p == "src" || p == "it").map_or(0, |at| at + 1);
    let mut own = parts[root..].to_vec();
    own.pop_if(|last| matches!(last.as_str(), "mod" | "lib" | "main"));
    modules.len() >= own.len()
        && own.iter().zip(&modules).all(|(o, m)| o == m)
        && modules[own.len()..].iter().all(|m| text.contains(&format!("mod {m} {{")))
        && text.contains(&format!("fn {function}("))
}

/// What a filter with `priority` names and the workspace doesn't have. A clause in a form that this reader doesn't know is an error too:
/// nextest itself says nothing about a name that is gone.
fn gone(filter: &str, sources: &[Source], packages: &[String]) -> Vec<String> {
    let clause = Regex::new(r"(\w+)\(([^)]*)\)").unwrap();
    let mut out = Vec::new();
    for c in clause.captures_iter(filter) {
        let here = match (&c[1], c[2].strip_prefix('=')) {
            ("test", Some(path)) => sources.iter().any(|s| holds(s, path)),
            ("package", Some(name)) => packages.iter().any(|p| p == name),
            ("binary", Some("it")) => true,
            _ => false,
        };
        if !here {
            out.push(c[0].to_string());
        }
    }
    out
}

fn rust_files(top: &Path, dir: &Path, out: &mut Vec<Source>, packages: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if entry.file_type().unwrap().is_dir() && name != "target" && name != "node_modules" && !name.starts_with('.') {
            rust_files(top, &path, out, packages);
        } else if name.ends_with(".rs") {
            out.push((
                path.strip_prefix(top).unwrap().to_path_buf(),
                std::fs::read_to_string(&path).unwrap(),
            ));
        } else if name == "Cargo.toml" {
            let doc: toml::Table = std::fs::read_to_string(&path).unwrap().parse().unwrap();
            packages.extend(doc.get("package").and_then(|p| p["name"].as_str()).map(str::to_string));
        }
    }
}

/// A test that is renamed would start late again, and nobody would see it.
#[test]
fn each_test_that_is_to_start_first_is_there() {
    let mut named = 0;
    for workspace in ["tools/paddock-dev", "kit", "apps/dyno"] {
        let folder = root().join(workspace);
        let text = std::fs::read_to_string(folder.join(".config/nextest.toml")).unwrap();
        let doc: toml::Table = text.parse().unwrap();
        let overrides = doc["profile"]["default"]["overrides"].as_array().unwrap();
        let (mut sources, mut packages) = (Vec::new(), Vec::new());
        rust_files(&folder, &folder, &mut sources, &mut packages);
        // The two cost classes are held by `test_cost`.
        let first = overrides
            .iter()
            .filter(|o| o.get("priority").is_some() && o.get("test-group").is_none());
        for filter in first.map(|o| o["filter"].as_str().unwrap()) {
            named += 1;
            assert_eq!(
                gone(filter, &sources, &packages),
                Vec::<String>::new(),
                "{workspace}/.config/nextest.toml"
            );
            assert_eq!(
                gone(&filter.replace("(=", "(=not_"), &sources, &packages).len(),
                filter.matches("(=").count(),
                "the control"
            );
        }
    }
    assert!(named >= 3, "{named} filters were looked at");
}

#[test]
fn a_test_that_moved_to_another_module_is_gone() {
    let source = |place: &str| (PathBuf::from(place), "mod tests {\n fn one() {}\n}".to_string());
    for (place, path, want) in [
        ("crates/x/src/a/b.rs", "a::b::tests::one", true),
        ("crates/x/src/a/b/mod.rs", "a::b::tests::one", true),
        ("crates/x/src/lib.rs", "tests::one", true),
        ("tests/it/a.rs", "a::tests::one", true),
        ("tests/it/c.rs", "a::tests::one", false),
        ("crates/x/src/a.rs", "a::b::tests::one", false),
        ("crates/x/src/a/b.rs", "a::tests::one", false),
        ("crates/x/src/a/b.rs", "a::b::tests::two", false),
    ] {
        assert_eq!(holds(&source(place), path), want, "{place} {path}");
    }
}
