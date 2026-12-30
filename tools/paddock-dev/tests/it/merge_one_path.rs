//! The one definition of how the tool merges (`paddock_dev::merge_drivers`, user decision 513, ER-22, ER-33): a clone whose git
//! configuration names no merge driver merges as one that ran `./dev hooks install`, an unknown driver refuses, and rerere replays a
//! recorded resolution without staging it. Every case runs `git` in a real local repository, a copy of a template built once per
//! machine (rule 102); the attributes are the repository's own names (`merge=lists`).
// windows-twin: none: git runs the driver through `sh` with a Unix path of the binary (as lists_merge.rs)
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_dev::git::{Git, Out};
use paddock_dev::merge_drivers::{self, DRIVERS};
use paddock_testkit::TestCommand;
use paddock_testkit::git_fixture::{copy_tree, lf_only, template_with};
use std::path::{Path, PathBuf};
use std::process::Output;

const CONTRACT: &str = "conformance/paddock.ci.json";
const IDENT: [&str; 6] = [
    "-c",
    "user.name=t",
    "-c",
    "user.email=t@example.invalid",
    "-c",
    "commit.gpgsign=false",
];

fn git(cwd: &Path, args: &[&str]) -> Output {
    TestCommand::new("git").args(IDENT).args(args).current_dir(cwd).output().unwrap()
}

fn ok(cwd: &Path, args: &[&str]) {
    let out = git(cwd, args);
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn contract(ids: &[&str]) -> String {
    let skip: serde_json::Map<String, serde_json::Value> =
        ids.iter().map(|i| (i.to_string(), serde_json::json!("see gates.toml"))).collect();
    serde_json::to_string_pretty(&serde_json::json!({"conformance": {"skip": skip, "strict": ids}})).unwrap() + "\n"
}

/// `main` with checks C1 to C3, branches `a` (adds C4) and `b` (adds C5), one commit each, and `.gitattributes` giving the contract
/// `merge=<attribute>`. Neither branch's commit is a conflict alone; together they touch the same lines of the contract.
fn template_for(attribute: &str) -> PathBuf {
    template_with(
        &format!("merge-one-path-{attribute}"),
        include_str!("merge_one_path.rs"),
        &[attribute],
        |build, _ready, inputs| {
            let [attribute] = inputs else { unreachable!() };
            git(build, &["init", "-q", "-b", "main"]);
            lf_only(build);
            std::fs::create_dir_all(build.join("conformance")).unwrap();
            std::fs::write(build.join(CONTRACT), contract(&["C1", "C2", "C3"])).unwrap();
            std::fs::write(build.join(".gitattributes"), format!("/{CONTRACT} merge={attribute}\n")).unwrap();
            ok(build, &["add", "-A"]);
            ok(build, &["commit", "-q", "-m", "base"]);
            for (branch, id) in [("a", "C4"), ("b", "C5")] {
                ok(build, &["checkout", "-q", "-b", branch, "main"]);
                std::fs::write(build.join(CONTRACT), contract(&["C1", "C2", "C3", id])).unwrap();
                ok(build, &["commit", "-q", "-am", branch]);
            }
            ok(build, &["checkout", "-q", "main"]);
        },
    )
}

fn repo(attribute: &str) -> (tempfile::TempDir, PathBuf) {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("repo");
    copy_tree(&template_for(attribute), &root);
    (scratch, root)
}

/// A merge of `sha` in the checkout, with the tool's drivers passed as `./dev land` passes them ([`merge_drivers::merge_prefix`]).
fn merge_no_commit(root: &Path, exe: Option<&str>, sha: &str) -> Result<Out, String> {
    let prefix = merge_drivers::merge_prefix(root, exe)?;
    let mut args: Vec<&str> = IDENT.iter().copied().chain(prefix.iter().map(String::as_str)).collect();
    args.extend(["merge", "--no-commit", "--no-ff", sha]);
    Git::new(root).output(&args).map_err(|e| e.to_string())
}

fn sha(root: &Path, rev: &str) -> String {
    String::from_utf8(git(root, &["rev-parse", rev]).stdout).unwrap().trim().to_string()
}

/// Control: the clone has no `merge.lists.driver`, so git's plain merge of the two additions conflicts on the contract. This is what
/// ran before the one function.
#[test]
fn control_a_plain_merge_in_a_clone_without_the_driver_conflicts_on_the_contract() {
    let (_scratch, root) = repo("lists");
    ok(&root, &["merge", "-q", "--no-edit", "a"]);
    let second = git(&root, &["merge", "--no-commit", "--no-ff", "b"]);
    assert!(!second.status.success());
    let unmerged = String::from_utf8(git(&root, &["diff", "--name-only", "--diff-filter=U"]).stdout).unwrap();
    assert_eq!(unmerged.trim(), CONTRACT);
}

/// The tool's own options pass the driver: the same clone merges both additions.
#[test]
fn the_merge_passes_the_drivers_itself_and_the_two_additions_merge() {
    let (_scratch, root) = repo("lists");
    ok(&root, &["merge", "-q", "--no-edit", "a"]);
    let b = sha(&root, "b");
    let out = merge_no_commit(&root, Some(crate::dev_bin::PATH), &b).unwrap();
    assert!(out.ok, "{}{}", out.stdout, out.stderr);
    let text = std::fs::read_to_string(root.join(CONTRACT)).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        json["conformance"]["strict"],
        serde_json::json!(["C1", "C2", "C3", "C4", "C5"]),
        "{text}"
    );
}

/// Hiding one driver (the tool given no program, as in a test program) conflicts again: the test sees the driver.
#[test]
fn hiding_the_driver_turns_the_same_merge_into_a_conflict() {
    let (_scratch, root) = repo("lists");
    ok(&root, &["merge", "-q", "--no-edit", "a"]);
    let b = sha(&root, "b");
    let out = merge_no_commit(&root, None, &b).unwrap();
    assert!(!out.ok);
}

#[test]
fn an_unknown_driver_in_the_attributes_refuses_and_merges_nothing() {
    let (_scratch, root) = repo("mystery");
    ok(&root, &["merge", "-q", "--no-edit", "a"]);
    let before = sha(&root, "HEAD");
    let b = sha(&root, "b");
    let err = merge_no_commit(&root, Some(crate::dev_bin::PATH), &b).unwrap_err();
    assert!(
        err.starts_with("::error::") && err.contains("merge=mystery") && err.contains("Next step"),
        "{err}"
    );
    assert_eq!(err.lines().count(), 1);
    assert_eq!(sha(&root, "HEAD"), before);
    assert!(
        !git(&root, &["rev-parse", "--quiet", "--verify", "MERGE_HEAD"]).status.success(),
        "a merge was started"
    );
}

#[test]
fn the_built_in_drivers_and_every_table_driver_are_known() {
    for name in merge_drivers::BUILTIN.iter().copied().chain(DRIVERS.iter().map(|d| d.name)) {
        let (_scratch, root) = repo(name);
        assert_eq!(merge_drivers::check_attributes(&root), Ok(()), "{name}");
    }
}

/// `./dev hooks install` writes the same commands the table passes, relative to the checkout.
#[test]
fn hooks_install_writes_the_table_commands() {
    for (key, value) in [
        paddock_dev::hook::install::LESSONS_DRIVER,
        paddock_dev::hook::install::APPEND_DRIVER,
        paddock_dev::hook::install::LISTS_DRIVER,
    ] {
        let d = DRIVERS
            .iter()
            .find(|d| d.key == key)
            .unwrap_or_else(|| panic!("{key} is not in DRIVERS"));
        assert_eq!(value, format!("./dev {}", d.args));
    }
}

/// rerere with `autoupdate=false`: the recorded resolution is applied to the file, nothing is staged, and the merge still stops; git's
/// own line names the file.
#[test]
fn a_replayed_resolution_is_applied_but_never_staged_and_is_named() {
    let (_scratch, root) = repo("text");
    ok(&root, &["config", "rerere.enabled", "true"]);
    ok(&root, &["config", "rerere.autoupdate", "false"]);
    ok(&root, &["merge", "-q", "--no-edit", "a"]);
    let before = sha(&root, "HEAD");
    let first = git(&root, &["merge", "--no-commit", "--no-ff", "b"]);
    assert!(!first.status.success());
    // The hand resolution, recorded when it is committed.
    std::fs::write(root.join(CONTRACT), contract(&["C1", "C2", "C3", "C4", "C5"])).unwrap();
    ok(&root, &["add", CONTRACT]);
    ok(&root, &["commit", "-q", "--no-edit"]);
    ok(&root, &["reset", "-q", "--hard", &before]);
    let again = git(&root, &["merge", "--no-commit", "--no-ff", "b"]);
    assert!(!again.status.success(), "the merge must still stop");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&again.stdout),
        String::from_utf8_lossy(&again.stderr)
    );
    assert!(
        said.contains(&format!("Resolved '{CONTRACT}' using previous resolution.")),
        "{said}"
    );
    let unmerged = String::from_utf8(git(&root, &["diff", "--name-only", "--diff-filter=U"]).stdout).unwrap();
    assert_eq!(unmerged.trim(), CONTRACT, "the file is still unmerged (not staged)");
    let text = std::fs::read_to_string(root.join(CONTRACT)).unwrap();
    assert!(!text.contains("<<<<<<<"), "the recorded resolution is in the file: {text}");
}
