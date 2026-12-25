//! The one deleting path (user decision 2026-11-12): code under `tools/` that deletes folders goes through
//! `paddock_dev::safe_remove`. This test finds every other delete of a folder, a worktree or a git ref ([`PATTERNS`]) in the
//! non-test sources of `tools/` and fails unless the file is listed below, for that pattern, with its reason: a guard that one way in asks
//! and another doesn't was found three times (2026-12-24 and 25). A new call uses `safe_remove::remove`, or `delete_folder` for a folder
//! the caller made itself: both ask whether this is a test run. Files are not in it: `remove_file` of a lock or a scratch file is everywhere.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

const FOLDER: &str = "remove_dir_all";
const EMPTY: &str = "fs::remove_dir(";
const WORKTREE: &str = "\"worktree\", \"remove\"";
const REF: &str = "\"update-ref\", \"-d\"";
const PATTERNS: &[&str] = &[FOLDER, EMPTY, WORKTREE, REF];

/// (file, what it may call, why).
const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "tools/paddock-dev/src/safe_remove.rs",
        FOLDER,
        "`delete_folder`, the one delete of a folder",
    ),
    (
        "tools/paddock-dev/src/safe_remove/guard.rs",
        FOLDER,
        "its text explains the call; it goes through `delete_folder`",
    ),
    (
        "tools/paddock-dev/src/safe_remove/guard.rs",
        EMPTY,
        "the removal of a link (a junction on Windows), after the test run question",
    ),
    (
        "tools/paddock-dev/src/worktree/pool.rs",
        WORKTREE,
        "the one removal of a linked worktree, under the lane or slot lock; it asks",
    ),
    (
        "tools/paddock-dev/src/pre_push/mod.rs",
        WORKTREE,
        "the push gate's own throw-away worktree of the pushed commit; it asks",
    ),
    (
        "tools/paddock-dev/src/hook/rules/no_unscoped_cleanup.rs",
        WORKTREE,
        "the rule matches the words of a command; it deletes nothing",
    ),
    (
        "tools/paddock-dev/src/worktree/inventory.rs",
        REF,
        "`delete_branch`, the one delete of a local branch; it asks",
    ),
    (
        "tools/paddock-dev/src/queue/real.rs",
        REF,
        "only our copy of a branch that the server no longer has",
    ),
    (
        "tools/paddock-dev/src/ci_host/kept_clone.rs",
        EMPTY,
        "an empty hooks folder it made itself, and a link of the job",
    ),
    (
        "tools/paddock-dev/src/release_isolation/fixture.rs",
        FOLDER,
        "a test fixture's own temp folder",
    ),
    (
        "tools/paddock-dev/src/release_isolation/fixture.rs",
        EMPTY,
        "a test fixture's own temp folder",
    ),
    (
        "tools/paddock-dev/src/pre_push/tests/worktrees.rs",
        FOLDER,
        "a unit test's own temp folders",
    ),
];

/// The `.rs` files under `dir`. A folder named `tests` is skipped outside a `src` folder (the integration tests); inside one it is
/// unit-test code of the crate (`src/pre_push/tests/`) and is read like any other source.
///
/// "Inside a `src` folder" is judged on the path below `root` (the repository), never on the absolute path: a CI runner checks out
/// under a folder that is itself named `src` (`.../ci/home/src/paddock-checkout-...`), which made every folder count as source.
fn rust_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let in_src = dir.strip_prefix(root).unwrap_or(dir).components().any(|c| c.as_os_str() == "src");
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if name != "target" && (name != "tests" || in_src) && name != "node_modules" && !name.starts_with('.') {
                rust_files(root, &p, out);
            }
        } else if name.ends_with(".rs") {
            out.push(p);
        }
    }
}

#[test]
fn only_safe_remove_and_the_listed_callers_delete_folders_worktrees_and_refs_under_tools() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    rust_files(&repo, &repo.join("tools"), &mut files);
    assert!(files.len() > 30, "the scan found only {} files: wrong root?", files.len());
    let mut unlisted = Vec::new();
    let mut used = std::collections::BTreeSet::new();
    for f in files {
        let rel = paddock_testkit::path::text(f.strip_prefix(&repo).unwrap());
        let text = std::fs::read_to_string(&f).unwrap();
        for p in PATTERNS.iter().filter(|p| text.contains(**p)) {
            let entry = (rel.clone(), *p);
            if ALLOWED.iter().any(|(f, what, _)| (*f, *what) == (rel.as_str(), *p)) {
                used.insert(entry);
            } else {
                unlisted.push(entry);
            }
        }
    }
    assert!(
        unlisted.is_empty(),
        "these files delete past paddock_dev::safe_remove: {unlisted:?}. Call `safe_remove::remove`, or `safe_remove::delete_folder` for a folder the caller made."
    );
    let stale: Vec<_> = ALLOWED
        .iter()
        .filter(|(f, what, _)| !used.contains(&(f.to_string(), *what)))
        .collect();
    assert!(
        stale.is_empty(),
        "listed but no longer deleting (remove them from ALLOWED): {stale:?}"
    );
}

/// A checkout under a folder named `src` (the Mac and Windows runners) must not make every folder a source folder: test files of
/// `tests/` stay skipped, the unit tests below a real `src` stay read.
#[test]
fn a_checkout_under_a_folder_named_src_does_not_change_what_is_scanned() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("src").join("checkout");
    for f in ["tools/x/tests/it.rs", "tools/x/src/lib.rs", "tools/x/src/tests/unit.rs"] {
        let p = repo.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "").unwrap();
    }
    let mut files = Vec::new();
    rust_files(&repo, &repo.join("tools"), &mut files);
    let mut rel: Vec<_> = files
        .iter()
        .map(|f| paddock_testkit::path::text(f.strip_prefix(&repo).unwrap()))
        .collect();
    rel.sort();
    assert_eq!(rel, ["tools/x/src/lib.rs", "tools/x/src/tests/unit.rs"]);
}

/// A kept build folder is removed from only through `env_health::folders` (decision 805: `in_use` re-reads the folder's state and
/// holds its cargo locks for the whole removal). A production file that calls `remove_under` and reads a kept build folder (cargo's
/// lock files, `PADDOCK_BUILD_FOLDER`, the incremental folders) must be listed with its reason; the list only shrinks (ER-41), and an
/// entry whose file no longer does it fails the test.
const KEPT_FOLDER_REMOVERS: &[(&str, &str)] = &[
    (
        "tools/paddock-dev/src/env_health/folders.rs",
        "the one judgement (`in_use`) and the removals under it",
    ),
    (
        "tools/paddock-dev/src/pre_push/kept.rs",
        "it takes the cargo locks of a folder before it prunes, but it is NOT proven safe: it can still remove a folder under another push's running tests (no record, no process check). FOLLOW-UP: route it through `in_use`",
    ),
    (
        "tools/paddock-dev/src/ci_host/prune.rs",
        "the explicit `ci prune-folder` and `prune-build-folder --max-gb` commands and the uploaded installers' removal; FOLLOW-UP: route the cap through `in_use`",
    ),
];

/// The files among `sources` (repository-relative name, text) that remove from a kept build folder: production code that calls
/// `remove_under(` and reads one.
fn kept_folder_removers(sources: &[(String, String)]) -> Vec<String> {
    sources
        .iter()
        .filter(|(rel, _)| !rel.ends_with("tests.rs") && !rel.contains("/tests/"))
        .filter(|(_, text)| {
            let production = paddock_dev::check::lex::rust::production_lines(text).join("\n");
            let touches_kept = [".cargo-build-lock", "PADDOCK_BUILD_FOLDER", "incremental_folders("]
                .iter()
                .any(|w| production.contains(w));
            production.contains("remove_under(") && touches_kept
        })
        .map(|(rel, _)| rel.clone())
        .collect()
}

#[test]
fn a_kept_build_folder_is_removed_only_through_env_health_or_a_listed_caller() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    rust_files(&repo, &repo.join("tools/paddock-dev/src"), &mut files);
    assert!(files.len() > 30, "the scan found only {} files: wrong root?", files.len());
    let sources: Vec<(String, String)> = files
        .iter()
        .map(|f| {
            (
                paddock_testkit::path::text(f.strip_prefix(&repo).unwrap()),
                std::fs::read_to_string(f).unwrap(),
            )
        })
        .collect();
    let found = kept_folder_removers(&sources);
    let unlisted: Vec<_> = found.iter().filter(|f| !KEPT_FOLDER_REMOVERS.iter().any(|(a, _)| a == f)).collect();
    assert!(
        unlisted.is_empty(),
        "these files remove from a kept build folder without `env_health::folders::in_use`: {unlisted:?}. Remove through `RealGround` (it judges the folder again and holds its locks)."
    );
    let stale: Vec<_> = KEPT_FOLDER_REMOVERS
        .iter()
        .filter(|(a, _)| !found.iter().any(|f| f == a))
        .map(|(a, _)| *a)
        .collect();
    assert!(
        stale.is_empty(),
        "listed but no longer removing from a kept build folder (delete the entry): {stale:?}"
    );
}

/// A positive control (ER-33): a file shaped like a kept-folder remover is found, the same text in test code is not, and a file that
/// removes without touching a kept folder is not.
#[test]
fn the_kept_folder_lint_sees_a_remover_and_ignores_the_rest() {
    let remover = "fn f() { for i in incremental_folders(d) { safe_remove::remove_under(d, &i, None); } }";
    let sources = vec![
        ("tools/paddock-dev/src/x.rs".to_string(), remover.to_string()),
        ("tools/paddock-dev/src/x/tests.rs".to_string(), remover.to_string()),
        (
            "tools/paddock-dev/src/y.rs".to_string(),
            format!("#[cfg(test)]\nmod tests {{ {remover} }}"),
        ),
        (
            "tools/paddock-dev/src/z.rs".to_string(),
            "fn f() { remove_under(a, b, None); }".to_string(),
        ),
    ];
    assert_eq!(kept_folder_removers(&sources), ["tools/paddock-dev/src/x.rs"]);
}
