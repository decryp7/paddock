//! The names of the Dyno that is installed today stand only where that Dyno is meant: its folders, and the tests that keep the new names
//! apart from it. Anywhere else such a name would reach the installed Dyno's service, folder or helper.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

/// The files that speak of the installed Dyno.
const ALLOWED: [&str; 7] = [
    "app/src-tauri/src/old_app_folders.rs",
    "crates/dyno-agent/src/old_history/place.rs",
    "crates/dyno-agent/src/paths.rs",
    "crates/dyno-agent/src/service/tests.rs",
    "crates/dyno-core/src/names.rs",
    "crates/dyno-helper-service/src/tests.rs",
    "crates/dyno-platform/src/wakes.rs",
];

/// Whether `line` holds a name that only the installed Dyno has. A comment reaches nothing.
fn names_the_installed_dyno(line: &str) -> bool {
    let alone = |name: &str, ours: &str| line.match_indices(name).any(|(at, _)| !line[..at].ends_with(ours));
    !line.trim_start().starts_with("//")
        && (line.contains("net.decryptology.dyno") || alone("DYNO_DATA_DIR", "PADDOCK_") || alone("DynoHelper", "Paddock"))
}

fn rust_files(dir: &Path, into: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, into);
        } else if path.extension().is_some_and(|e| e == "rs") {
            into.push(path);
        }
    }
}

#[test]
fn no_old_name_stands_outside_its_list() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let mut files = Vec::new();
    for krate in std::fs::read_dir(root.join("crates")).unwrap() {
        rust_files(&krate.unwrap().path().join("src"), &mut files);
    }
    rust_files(&root.join("app/src-tauri/src"), &mut files);
    let mut found: Vec<String> = files
        .iter()
        .filter(|file| std::fs::read_to_string(file).unwrap().lines().any(names_the_installed_dyno))
        .map(|file| file.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"))
        .collect();
    found.sort();
    // The same files on both sides: a new place is an error, and so is an entry that has nothing to allow any more.
    assert_eq!(found, ALLOWED, "of {} files", files.len());
}
