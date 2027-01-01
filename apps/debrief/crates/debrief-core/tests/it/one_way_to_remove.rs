//! Debrief's own code removes something in one way: `paddock_env::remove_tree` and `remove_file`, which ask the guard for tests first.

use std::path::{Path, PathBuf};

const TEST_FILES: &[&str] = &["tests.rs", "testing.rs", "test_support.rs", "test_scratch.rs"];

/// The lines of `source` that remove a folder or a file another way, outside its tests. A tests module stands last in a file.
fn other_ways(source: &str) -> Vec<usize> {
    let mut lines = source.lines().enumerate().peekable();
    let mut found = Vec::new();
    while let Some((n, line)) = lines.next() {
        let tests_begin = line.trim_start().starts_with("#[cfg(") && line.contains("test");
        if tests_begin && lines.peek().is_some_and(|(_, next)| next.contains("mod ") && next.ends_with('{')) {
            break;
        }
        if (line.contains("remove_dir_all") || line.contains("fs::remove_file")) && !line.trim_start().starts_with("//") {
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
fn debrief_removes_through_the_one_door() {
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
    assert!(found.is_empty(), "use paddock_env::remove_tree or remove_file here: {found:#?}");
}

/// Whoever cleans up, removes single files of a folder or looks for an installed program asks the guard before the first step.
#[test]
fn what_cleans_up_or_looks_for_programs_asks_first() {
    const SWEEP: &str = "test_guard::before_sweep(";
    const REMOVE: &str = "test_guard::before_removing(";
    const INSTALLED: &str = "test_guard::before_installed(";
    let debrief = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (file, signature, question, within) in [
        ("app/src-tauri/src/diagnostics.rs", "pub fn prune_old_logs(", SWEEP, 5),
        ("app/src-tauri/src/storage/plan.rs", "pub fn clear(", SWEEP, 8),
        ("app/src-tauri/src/app_dirs.rs", "pub fn sweep_old_at(", SWEEP, 1),
        ("app/src-tauri/src/lifecycle.rs", "pub fn prune_instances(", SWEEP, 2),
        ("app/src-tauri/src/video/mod.rs", "fn sweep_scratch(", SWEEP, 1),
        ("app/src-tauri/src/storage/stores.rs", "fn clear_if(", SWEEP, 1),
        ("app/src-tauri/src/engine/mod.rs", "fn sweep_scratch(", SWEEP, 1),
        ("crates/debrief-agent/src/log.rs", "pub fn prune_old(", SWEEP, 2),
        ("crates/debrief-symbols/src/cache.rs", "pub fn prune(", REMOVE, 1),
        ("app/src-tauri/src/snapshots.rs", "pub fn prune_at(", REMOVE, 1),
        ("app/src-tauri/src/services/profile.rs", "fn archive(", REMOVE, 2),
        ("crates/debrief-store-duck/src/lib.rs", "pub fn create_with(", REMOVE, 1),
        ("crates/debrief-video/src/record.rs", "pub fn save(", REMOVE, 2),
        ("crates/chromium-driver/src/discover.rs", "pub fn find(", INSTALLED, 1),
        ("crates/debrief-video/src/runtime/detect.rs", "pub fn detect(", INSTALLED, 1),
        ("app/src-tauri/src/opener.rs", "fn installed_vscode(", INSTALLED, 1),
    ] {
        let source = std::fs::read_to_string(debrief.join(file)).unwrap();
        assert!(
            paddock_testkit::only_on_ci::asks_first(&source, signature, question, within),
            "{file}: `{signature}` begins without `{question}`"
        );
    }
}

#[test]
fn another_way_is_seen_and_a_test_may_use_it() {
    let source = "// remove_dir_all\nfn a() {\n    fs::remove_dir_all(d);\n    std::fs::remove_file(f);\n}\n#[cfg(test)]\nmod tests {\n    fs::remove_dir_all(d);\n}\n";
    assert_eq!(other_ways(source), [3, 4]);
}
