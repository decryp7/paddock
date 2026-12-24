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
        "tools/paddock-dev/src/safe_remove/tests.rs",
        "the shared check's own tests, in their temp folders",
    ),
    (
        "tools/paddock-dev/src/safe_remove/aside.rs",
        "part of the shared check: the emptied folder of a thing that came back or is gone (remove_dir, never recursive)",
    ),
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
        "git's own entry of a worktree whose folder is gone already; only safe_remove calls it",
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
        "tools/paddock-dev/src/pre_push/kept.rs",
        "it takes the cargo locks of a folder before it prunes, but it is NOT proven safe: it can still remove a folder under another push's running tests (no record, no process check). FOLLOW-UP: route it through `safe_remove::Kind::KeptBuild`",
    ),
    (
        "tools/paddock-dev/src/ci_host/prune.rs",
        "the explicit `ci prune-folder` and `prune-build-folder --max-gb` commands and the uploaded installers' removal; FOLLOW-UP: route the cap through `safe_remove::Kind::KeptBuild`",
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
        "these files remove from a kept build folder without the one removal: {unlisted:?}. Remove through `safe_remove::remove_kind` (`Kind::KeptBuild`; it judges the folder again and holds its cargo locks)."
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

/// The four kinds of folder that may hold work (a worktree, a run's temp folder, agent scratch, a build output) are removed only
/// through `safe_remove::remove_kind`, which asks its rule table. The lighter `remove_under` and `remove_in_mount` ask one thing (the
/// root), so every production file that calls one is listed here with what it removes, none of the four. The list only shrinks
/// (ER-41).
const LIGHTER_CALLERS: &[(&str, &str)] = &[
    ("tools/paddock-dev/src/audit/mod.rs", "the audit's own work folder"),
    ("tools/paddock-dev/src/ci_cargo_downloads.rs", "cargo download caches on a runner"),
    ("tools/paddock-dev/src/ci_dev_tool_store.rs", "the dev tool store's entries"),
    ("tools/paddock-dev/src/ci_host/cleanup.rs", "a CI job's host clean-up"),
    (
        "tools/paddock-dev/src/ci_host/host_tools.rs",
        "the host tool installer's work folder",
    ),
    ("tools/paddock-dev/src/ci_host/kept_clone.rs", "the runner's kept clone"),
    ("tools/paddock-dev/src/ci_host/node_caches.rs", "a job's node caches and links"),
    ("tools/paddock-dev/src/ci_host/prune.rs", "the runner's kept folders and installers"),
    ("tools/paddock-dev/src/ci_host/stable_workspace.rs", "the runner's stable workspace"),
    (
        "tools/paddock-dev/src/ci_isolation/git_copies.rs",
        "a job's private git copies on a runner",
    ),
    ("tools/paddock-dev/src/ci_setup_rust.rs", "the toolchain mount on a runner"),
    ("tools/paddock-dev/src/deps_cache.rs", "entries of the shared npm cache"),
    (
        "tools/paddock-dev/src/heavy_install.rs",
        "a tool install's work folder and old installs",
    ),
    ("tools/paddock-dev/src/mutants_gate.rs", "the mutation run's scratch"),
    ("tools/paddock-dev/src/pre_push/exec.rs", "old push log folders"),
    (
        "tools/paddock-dev/src/pre_push/kept.rs",
        "incremental caches of the gate's kept build folders",
    ),
];

/// The production files among `sources` that call the lighter removal (the guard itself aside).
fn lighter_callers(sources: &[(String, String)]) -> Vec<String> {
    sources
        .iter()
        .filter(|(rel, _)| !rel.ends_with("tests.rs") && !rel.contains("/tests/") && !rel.ends_with("safe_remove/guard.rs"))
        .filter(|(_, text)| {
            let production = paddock_dev::check::lex::rust::production_lines(text).join("\n");
            production.contains("remove_under(") || production.contains("remove_in_mount(")
        })
        .map(|(rel, _)| rel.clone())
        .collect()
}

fn sources() -> Vec<(String, String)> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    rust_files(&repo, &repo.join("tools/paddock-dev/src"), &mut files);
    assert!(files.len() > 30, "the scan found only {} files: wrong root?", files.len());
    files
        .iter()
        .map(|f| {
            (
                paddock_testkit::path::text(f.strip_prefix(&repo).unwrap()),
                std::fs::read_to_string(f).unwrap(),
            )
        })
        .collect()
}

#[test]
fn the_lighter_removal_is_called_only_by_the_listed_files() {
    let found = lighter_callers(&sources());
    let unlisted: Vec<_> = found.iter().filter(|f| !LIGHTER_CALLERS.iter().any(|(a, _)| a == f)).collect();
    assert!(
        unlisted.is_empty(),
        "these files remove with `remove_under`, which asks only for the root: {unlisted:?}. A worktree, a run temp folder, agent scratch or a build output goes through `safe_remove::remove_kind`."
    );
    let stale: Vec<_> = LIGHTER_CALLERS
        .iter()
        .filter(|(a, _)| !found.iter().any(|f| f == a))
        .map(|(a, _)| *a)
        .collect();
    assert!(stale.is_empty(), "listed but no longer calling it (delete the entry): {stale:?}");
    // The control (ER-33): a call is seen, one in test code is not.
    let call = "fn f() { safe_remove::remove_under(a, b, None); }";
    let planted = vec![
        ("tools/paddock-dev/src/x.rs".to_string(), call.to_string()),
        (
            "tools/paddock-dev/src/y.rs".to_string(),
            format!("#[cfg(test)]\nmod tests {{ {call} }}"),
        ),
    ];
    assert_eq!(lighter_callers(&planted), ["tools/paddock-dev/src/x.rs"]);
}

/// `worktree::pool` moves a worktree and forgets it and asks nothing, so only the one removal calls it.
#[test]
fn a_worktree_is_moved_or_forgotten_only_through_the_one_removal() {
    let calls = ["pool::rename(", "pool::let_go(", "pool::take_up(", "pool::forget("];
    let callers: Vec<String> = sources()
        .into_iter()
        .filter(|(rel, _)| !rel.ends_with("tests.rs") && !rel.contains("/tests/"))
        .filter(|(_, text)| {
            let code = paddock_dev::check::lex::rust::production_lines(text).join("\n");
            calls.iter().any(|c| code.contains(c))
        })
        .map(|(rel, _)| rel)
        .collect();
    assert_eq!(callers, ["tools/paddock-dev/src/safe_remove/aside.rs"]);
}
