//! The one deleting path (user decision 2026-11-12): code under `tools/` that deletes folders goes through
//! `paddock_dev::safe_remove`. This test finds every other call of `remove_dir_all`, `fs::remove_dir(` and
//! `git worktree remove` in the non-test sources of `tools/` and fails unless the file is listed below with its reason. A new
//! deleting call elsewhere must use `safe_remove::remove`; the listed callers adopt it in follow-ups (the first two are the
//! worktree drop of `fix/worktree-drop-after-release` and the CI slot sweep).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

/// (file, why it may delete for now).
const ALLOWED: &[(&str, &str)] = &[
    ("tools/paddock-dev/src/safe_remove.rs", "the shared check itself"),
    (
        "tools/paddock-dev/src/ci_isolation/tmpdir.rs",
        "a job's own temp and socket folders, not a dev-targets root",
    ),
    (
        "tools/paddock-dev/src/ci_isolation/slotflow.rs",
        "FOLLOW-UP: the CI slot sweep of kept folders (idle-run) adopts safe_remove",
    ),
    (
        "tools/paddock-dev/src/worktree/pool.rs",
        "the one `git worktree remove` of a linked worktree, under the lane or slot lock (`worktree drop`, `clean` and safe_remove call it); FOLLOW-UP: adopts safe_remove's proof",
    ),
    (
        "tools/paddock-dev/src/release_isolation/fixture.rs",
        "a test fixture's own temp folder",
    ),
    (
        "tools/paddock-dev/src/merge_check/hakari.rs",
        "its own scratch copy in the temp folder, made and removed by the same check (fix/merge-check-hakari)",
    ),
    (
        "tools/paddock-dev/src/ci_setup_rust.rs",
        "its own download folder in the job's temp folder, made and removed by the same step (ci setup-rust)",
    ),
    (
        "tools/paddock-dev/src/pre_push/mod.rs",
        "the push gate's own throw-away worktree of the pushed commit (git worktree remove of the path it added)",
    ),
    (
        "tools/paddock-dev/src/pre_push/tests/worktrees.rs",
        "a unit test's own temp folders",
    ),
    (
        "tools/paddock-dev/src/hook/rules/no_unscoped_cleanup.rs",
        "the guard rule matches the `worktree remove` words of a command; it deletes nothing",
    ),
    (
        "tools/paddock-dev/src/safe_remove/guard.rs",
        "the shared check itself: the root-and-link guard (`remove_under`) of the CI host steps",
    ),
    (
        "tools/paddock-dev/src/safe_remove/leftover.rs",
        "the shared check itself: the removal of build output and test leftovers (remove_dir of folders it has emptied)",
    ),
    (
        "tools/paddock-dev/src/ci_host/guardian_as_user.rs",
        "its own private scratch folder, made and removed by the same step (ci guardian-as-user)",
    ),
    (
        "tools/paddock-dev/src/ci_host/kept_clone.rs",
        "an empty hooks folder it made itself (remove_dir, never recursive), not a work folder",
    ),
];

const PATTERNS: &[&str] = &["remove_dir_all", "fs::remove_dir(", "\"worktree\", \"remove\""];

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
fn only_safe_remove_and_the_listed_callers_delete_folders_under_tools() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    rust_files(&repo, &repo.join("tools"), &mut files);
    assert!(files.len() > 30, "the scan found only {} files: wrong root?", files.len());
    let mut unlisted = Vec::new();
    let mut used = std::collections::BTreeSet::new();
    for f in files {
        let rel = paddock_testkit::path::text(f.strip_prefix(&repo).unwrap());
        let text = std::fs::read_to_string(&f).unwrap();
        if !PATTERNS.iter().any(|p| text.contains(p)) {
            continue;
        }
        if ALLOWED.iter().any(|(a, _)| *a == rel) {
            used.insert(rel);
        } else {
            unlisted.push(rel);
        }
    }
    assert!(
        unlisted.is_empty(),
        "these files delete folders without paddock_dev::safe_remove: {unlisted:?}. Call `safe_remove::remove` (or list the file in ALLOWED with the follow-up that adopts it)."
    );
    let stale: Vec<_> = ALLOWED.iter().filter(|(a, _)| !used.contains(*a)).map(|(a, _)| *a).collect();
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
