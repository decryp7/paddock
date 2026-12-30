//! Rules of the folder kit/ that nothing else holds.

use std::path::{Path, PathBuf};
use toml::Table;

fn kit() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn table(path: impl AsRef<Path>) -> Table {
    let path = kit().join(path);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .parse()
        .unwrap()
}

fn folders(of: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(of).unwrap().map(Result::unwrap);
    entries
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().into_string().unwrap())
        .collect()
}

/// The names in every list of dependencies of a manifest, those for one system included.
fn dependencies(manifest: &Table, names: &mut Vec<String>) {
    for (key, value) in manifest {
        let Some(inner) = value.as_table() else { continue };
        if key.ends_with("dependencies") {
            names.extend(
                inner
                    .iter()
                    .map(|(name, spec)| spec.get("package").and_then(|p| p.as_str()).unwrap_or(name).to_owned()),
            );
        } else {
            dependencies(inner, names);
        }
    }
}

#[test]
fn only_paddock_kit_names_gpui() {
    let workspace = table("Cargo.toml");
    let members: Vec<_> = workspace["workspace"]["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m.as_str().unwrap())
        .collect();
    let naming = members.into_iter().filter(|member| {
        let mut names = Vec::new();
        dependencies(&table(format!("{member}/Cargo.toml")), &mut names);
        names.iter().any(|n| n.starts_with("gpui"))
    });
    assert_eq!(naming.collect::<Vec<_>>(), ["paddock-kit"]);
}

#[test]
fn no_part_of_tauri_is_in_the_lock_file() {
    let lock = table("Cargo.lock");
    let names: Vec<_> = lock["package"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"gpui"), "the lock file was not read");
    // The one exception shows notifications on Windows and has nothing else of Tauri.
    let tauri = names
        .iter()
        .filter(|n| (n.starts_with("tauri") || **n == "wry") && **n != "tauri-winrt-notification");
    assert_eq!(tauri.collect::<Vec<_>>(), Vec::<&&str>::new());
}

#[test]
fn a_file_in_kit_belongs_to_the_project_kit() {
    let graph = table("../docs/repo-graph.toml");
    let mut projects = graph["project"].as_array().unwrap().iter();
    let kit = projects
        .find(|p| p["folder"].as_str() == Some("kit"))
        .expect("no project holds the folder kit");
    assert_eq!(kit["id"].as_str(), Some("kit"));
}

/// Files of kit/ that hold one of these words.
fn naming(words: &[String], folder: &Path, found: &mut Vec<String>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let ends = |list: &[&str]| path.extension().and_then(|e| e.to_str()).is_some_and(|e| list.contains(&e));
        if path.is_dir() && !path.ends_with("target") {
            naming(words, &path, found);
        } else if ends(&["rs", "toml", "md", "json"]) {
            let text = std::fs::read_to_string(&path).unwrap().to_lowercase();
            let named = text
                .split(|c: char| !c.is_alphanumeric())
                .find(|word| words.iter().any(|w| w == word));
            found.extend(named.map(|word| format!("{}: {word}", path.display())));
        }
    }
}

#[test]
fn the_kit_names_no_app() {
    // The demos carry ordinary words in their names.
    let apps: Vec<_> = folders(&kit().join("../apps")).into_iter().filter(|a| !a.contains('-')).collect();
    assert!(apps.len() > 3, "only {apps:?} were found under apps/");
    let mut found = Vec::new();
    naming(&apps, &kit(), &mut found);
    assert_eq!(found, Vec::<String>::new());
    // The search can see a name.
    naming(&["bundled".into()], &kit(), &mut found);
    assert!(!found.is_empty());
}
