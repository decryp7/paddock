//! The one deleting path (user decision 2026-11-12): code under `tools/` deletes folders through `paddock_dev::safe_remove`. This test
//! finds every other delete of a folder, a worktree or a local branch ([`KINDS`]) in the Rust sources of `tools/` and fails unless
//! the file is listed below with that kind, the number of calls and the reason: a guard that one way in asks and another doesn't was found three
//! times (2026-12-24 and 25). A new call uses `safe_remove::remove` or `remove_under`: they ask whether this is a test run, and a folder goes
//! whole or stays whole. `delete_folder` deletes where the folder is, so half of it can stay under its name; that is right only for one that
//! nobody but its maker reads, and each such call stands below with its reason (roadmap 1878).
//!
//! **Not covered,** so look yourself: single files (`remove_file`), `git clean` and `git reset`, a delete in a script or a program that is
//! started (`rm`, `rmdir`), branches on the server (`push --delete`), and the crates in `crates/` that the tools use.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

const FOLDER: &str = "a folder with all in it";
const IN_PLACE: &str = "a folder where it is, so that half of it can stay under its name";
const EMPTY: &str = "an empty folder";
const WORKTREE: &str = "a worktree";
const BRANCH: &str = "a branch";

/// What a delete looks like in code without its white space, `.arg(a).arg(b)` read as `a, b`.
const KINDS: &[(&str, &[&str])] = &[
    (FOLDER, &["remove_dir_all"]),
    (IN_PLACE, &["delete_folder("]),
    (EMPTY, &["::remove_dir("]),
    (WORKTREE, &["\"worktree\",\"remove\""]),
    (BRANCH, &["\"update-ref\",\"-d\"", "\"branch\",\"-d\"", "\"branch\",\"-D\""]),
];

/// (file below `tools/paddock-dev/src`, what it deletes, in how many calls, why).
const ALLOWED: &[(&str, &str, usize, &str)] = &[
    ("safe_remove.rs", FOLDER, 1, "`delete_folder`, the one delete of a folder; it asks"),
    ("safe_remove.rs", IN_PLACE, 1, "`delete_folder` itself"),
    (
        "safe_remove/guard.rs",
        IN_PLACE,
        5,
        "under the name it was moved to, and a folder that can never be moved",
    ),
    ("safe_remove/whole.rs", IN_PLACE, 3, "in the place that folders were moved to"),
    (
        "ci_isolation/tmpdir.rs",
        IN_PLACE,
        2,
        "a job's own temp folder; its owner file stays until it is gone, and each job's sweep goes by that",
    ),
    ("ci_isolation/git_copies.rs", IN_PLACE, 4, "unit tests' own temp folders"),
    ("ci_setup_rust.rs", IN_PLACE, 1, "the download folder of this one process"),
    ("ci_host/guardian_as_user.rs", IN_PLACE, 1, "the scratch folder of this one run"),
    ("merge_check/hakari.rs", IN_PLACE, 1, "the scratch checkout of this one run"),
    (
        "pre_push/mod.rs",
        IN_PLACE,
        1,
        "git's entry of the push gate's own throw-away worktree that is gone; the next push takes what stays",
    ),
    ("pre_push/tests/worktrees.rs", IN_PLACE, 2, "a unit test's own temp folders"),
    ("wait_lock.rs", IN_PLACE, 1, "a unit test's own temp folder"),
    ("worktree/inventory.rs", IN_PLACE, 2, "unit tests' own temp folders"),
    ("hook/install.rs", IN_PLACE, 1, "a unit test's own temp folder"),
    (
        "safe_remove/guard.rs",
        EMPTY,
        1,
        "a link (a junction on Windows), after the same question",
    ),
    (
        "safe_remove/rest.rs",
        EMPTY,
        2,
        "what a removal left of the folder it made itself, after the same question",
    ),
    (
        "worktree/pool.rs",
        WORKTREE,
        1,
        "the one removal of a linked worktree, under the lane or slot lock; it asks",
    ),
    (
        "pre_push/mod.rs",
        WORKTREE,
        1,
        "the push gate's own throw-away worktree of the pushed commit; it asks",
    ),
    (
        "worktree/inventory.rs",
        BRANCH,
        1,
        "`delete_branch`, the one delete of a local branch; it asks",
    ),
    (
        "queue/real.rs",
        BRANCH,
        1,
        "does not ask: only our copy of a server branch, which the next fetch brings back",
    ),
    (
        "ci_host/kept_clone.rs",
        EMPTY,
        2,
        "does not ask: an empty hooks folder it made itself, and a link of the job",
    ),
    ("release_isolation/fixture.rs", FOLDER, 2, "a test fixture's own temp folder"),
    ("release_isolation/fixture.rs", EMPTY, 1, "a test fixture's own temp folder"),
    ("pre_push/tests/worktrees.rs", FOLDER, 3, "a unit test's own temp folders"),
    ("pre_push/tests/base_choice.rs", BRANCH, 2, "a unit test's own repository"),
    ("merge_check/branches_open/tests.rs", BRANCH, 1, "a unit test's own repository"),
];

/// How many deletes of each kind the code of `text` holds; a comment line is no code.
fn deletes(text: &str) -> Vec<(&'static str, usize)> {
    let code: String = text
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .flat_map(|l| l.chars().filter(|c| !c.is_whitespace()))
        .collect();
    let code = code.replace(").arg(", ",");
    KINDS
        .iter()
        .map(|(kind, shapes)| (*kind, shapes.iter().map(|s| code.matches(s).count()).sum()))
        .filter(|(_, n)| *n > 0)
        .collect()
}

/// Every (file, kind) of `sources` (repository-relative name, text) whose number of calls is not the listed one, with both numbers.
fn unlisted(sources: &[(String, String)]) -> Vec<String> {
    let listed = |file: &str, kind: &str| {
        let of = ALLOWED
            .iter()
            .find(|(f, k, ..)| *k == kind && file.strip_prefix("tools/paddock-dev/src/") == Some(*f));
        of.map_or(0, |(_, _, n, _)| *n)
    };
    let mut bad = Vec::new();
    for (file, text) in sources {
        let found = deletes(text);
        for (kind, _) in KINDS {
            let n = found.iter().find(|(k, _)| k == kind).map_or(0, |(_, n)| *n);
            if n != listed(file, kind) {
                bad.push(format!("{file}: {n} call(s) that delete {kind}, {} listed", listed(file, kind)));
            }
        }
    }
    bad
}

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
        if paddock_testkit::path::is_dir(&p) {
            if name != "target" && (name != "tests" || in_src) && name != "node_modules" && !name.starts_with('.') {
                rust_files(root, &p, out);
            }
        } else if name.ends_with(".rs") {
            out.push(p);
        }
    }
}

/// The Rust sources under `tools/` that a program is built from, unit tests inside `src` among them: (repository-relative name, text).
fn sources() -> Vec<(String, String)> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    rust_files(&repo, &repo.join("tools"), &mut files);
    assert!(files.len() > 30, "the scan found only {} files: wrong root?", files.len());
    let text = |f: &PathBuf| std::fs::read_to_string(f).unwrap();
    files
        .iter()
        .map(|f| (paddock_testkit::path::text(f.strip_prefix(&repo).unwrap()), text(f)))
        .collect()
}

#[test]
fn only_safe_remove_and_the_listed_callers_delete_folders_worktrees_and_branches_under_tools() {
    let sources = sources();
    let bad = unlisted(&sources);
    assert!(
        bad.is_empty(),
        "{bad:#?}\nDelete through `safe_remove::remove` or `safe_remove::remove_under`. A listed call that is gone leaves ALLOWED."
    );
    for (f, ..) in ALLOWED {
        assert!(sources.iter().any(|(s, _)| s.ends_with(f)), "{f} is listed and is not there");
    }
}

/// The control (ER-33): a planted delete of each kind is found in a new file, one more is found in a file that is listed, and a comment is not.
#[test]
fn the_audit_sees_a_planted_delete_of_each_kind() {
    let planted = [
        "std::fs::remove_dir_all(p)",
        "crate::safe_remove::delete_folder(p)",
        "f::remove_dir(p)",
        "git(&[\n    \"worktree\",\n    \"remove\",\n    p,\n])",
        "cmd.arg(\"worktree\")\n    .arg(\"remove\")",
        "git(&[\n    \"update-ref\",\n    \"-d\",\n    r,\n])",
        "git(&[\"branch\", \"-d\", b])",
        "git(&[\"branch\", \"-D\", b])",
    ];
    let new = "tools/paddock-dev/src/new.rs".to_string();
    for text in planted {
        assert_eq!(unlisted(&[(new.clone(), text.to_string())]).len(), 1, "{text}");
        assert!(
            unlisted(&[(new.clone(), format!("// {}", text.replace('\n', " ")))]).is_empty(),
            "{text}"
        );
    }
    let mut sources = sources();
    let push = sources.iter_mut().find(|(f, _)| f.ends_with("src/pre_push/mod.rs")).unwrap();
    push.1.push_str(planted[3]);
    assert_eq!(unlisted(&sources).len(), 1, "a second call in a listed file");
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
