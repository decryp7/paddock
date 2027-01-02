//! Whoever waits for a file lock does it with `paddock_proc::waiting_lock` (roadmap 1807). A loop of its own had an end of its own, from 15 s to
//! 90 minutes, and most did not say whom they waited for. The locks here guard what is replaced or deleted, so a file that loses its call
//! turns this red too.
//!
//! It reads the shipped code of `tools/paddock-dev/src`, `crates/devkit-roadmap/src` and `crates/paddock-run/src/front`, no other folder. It goes
//! by file: a second wait in a file that is listed, and one that goes, are not seen as long as another one stays in it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

/// Who waits, all of them.
const WAITS: &[&str] = &[
    "crates/devkit-roadmap/src/store.rs",
    "crates/paddock-run/src/front/install.rs",
    "tools/paddock-dev/src/check/c202/types.rs",
    "tools/paddock-dev/src/ci_dev_tool_store.rs",
    "tools/paddock-dev/src/ci_runs/fix_items.rs",
    "tools/paddock-dev/src/ci_runs/tool_clone.rs",
    "tools/paddock-dev/src/ci_windows_files.rs",
    "tools/paddock-dev/src/deps_cache.rs",
    "tools/paddock-dev/src/land/real.rs",
    "tools/paddock-dev/src/next/folder.rs",
    // A test holds the lock as another program would.
    "tools/paddock-dev/src/next/folder_tests.rs",
    "tools/paddock-dev/src/pre_push/exec.rs",
    "tools/paddock-dev/src/prerequisites/mod.rs",
    "tools/paddock-dev/src/worktree/away.rs",
    "tools/paddock-dev/src/worktree/owners.rs",
];

/// Who looks once whether a lock is free, and does not wait for it.
const LOOKS: &[&str] = &[
    // The ticket of the caller itself, and whether another one's holder has ended.
    "tools/paddock-dev/src/ci_runs/dispatch_queue.rs",
    // A second run of the same tip is refused.
    "tools/paddock-dev/src/ci_runs/rule54/record.rs",
    // `worktree add` takes what is ready, and the eviction passes over what is in use.
    "tools/paddock-dev/src/deps_cache.rs",
    // Whether cargo builds in a folder.
    "tools/paddock-dev/src/env_health/folders.rs",
];

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if paddock_testkit::path::is_dir(&path) {
            if name != "tests" {
                files(&path, out);
            }
        } else if name.ends_with(".rs") && name != "tests.rs" {
            out.push(path);
        }
    }
}

/// Whether shipped code in `text` calls `what`.
fn calls(text: &str, what: &str) -> bool {
    let lines = paddock_dev::check::lex::rust::production_lines(text);
    lines.iter().any(|l| !l.trim_start().starts_with("//") && l.contains(what))
}

#[test]
fn every_wait_for_a_lock_is_the_shared_one() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut all = Vec::new();
    for dir in ["tools/paddock-dev/src", "crates/devkit-roadmap/src", "crates/paddock-run/src/front"] {
        files(&repo.join(dir), &mut all);
    }
    let calling = |what: &str| {
        let mut found: Vec<String> = all
            .iter()
            .filter(|f| calls(&std::fs::read_to_string(f).unwrap(), what))
            .map(|f| paddock_testkit::path::text(f.strip_prefix(&repo).unwrap()))
            .collect();
        found.sort();
        found
    };
    assert_eq!(
        calling("LockWait::new("),
        WAITS,
        "a file that waits is missing here, or no longer waits"
    );
    assert_eq!(
        calling("HeldLock::"),
        LOOKS,
        "wait with `paddock_proc::waiting_lock`; a file that looks once and doesn't wait stands here with its reason"
    );
}

#[test]
fn a_call_is_found_in_shipped_code_only() {
    let own = "fn f() {\n    HeldLock::lock(file, mode);\n}\n";
    assert!(calls(own, "HeldLock::"));
    for text in [format!("#[cfg(test)]\nmod t {{\n{own}}}\n"), "// HeldLock::lock(file)\n".into()] {
        assert!(!calls(&text, "HeldLock::"), "{text}");
    }
}
