//! Debrief's own code removes a folder in one way: `paddock_env::remove_tree`, which asks the guard for tests first.

use std::path::{Path, PathBuf};

const TEST_FILES: &[&str] = &["tests.rs", "testing.rs", "test_support.rs", "test_scratch.rs"];

/// The lines of `source` that remove a folder another way, outside its tests. A tests module stands last in a file.
fn other_ways(source: &str) -> Vec<usize> {
    let mut lines = source.lines().enumerate().peekable();
    let mut found = Vec::new();
    while let Some((n, line)) = lines.next() {
        let tests_begin = line.trim_start().starts_with("#[cfg(") && line.contains("test");
        if tests_begin && lines.peek().is_some_and(|(_, next)| next.contains("mod ") && next.ends_with('{')) {
            break;
        }
        if line.contains("remove_dir_all") && !line.trim_start().starts_with("//") {
            found.push(n + 1);
        }
    }
    found
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if path.is_dir() {
            if name != "tests" {
                rust_files(&path, out);
            }
        } else if name.ends_with(".rs") && !TEST_FILES.contains(&name) && !name.starts_with("fake") {
            out.push(path);
        }
    }
}

#[test]
fn debrief_removes_folders_through_the_one_function() {
    let debrief = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    rust_files(&debrief.join("app/src-tauri/src"), &mut files);
    for krate in std::fs::read_dir(debrief.join("crates")).unwrap() {
        let source = krate.unwrap().path().join("src");
        if source.is_dir() {
            rust_files(&source, &mut files);
        }
    }
    assert!(files.len() > 300, "only {} files were looked at", files.len());
    let found: Vec<String> = files
        .iter()
        .flat_map(|file| {
            let source = std::fs::read_to_string(file).unwrap();
            other_ways(&source)
                .into_iter()
                .map(|line| format!("{}:{line}", file.display()))
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(found.is_empty(), "use paddock_env::remove_tree here: {found:#?}");
}

#[test]
fn another_way_is_seen_and_a_test_may_use_it() {
    let source = "// remove_dir_all\nfn a() {\n    fs::remove_dir_all(d);\n}\n#[cfg(test)]\nmod tests {\n    fs::remove_dir_all(d);\n}\n";
    assert_eq!(other_ways(source), [3]);
}
