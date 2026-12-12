//! C186 (code, workflows and checks name no development machine, ER-62): the Rust host over fixture trees, the positive control, a
//! tree with nothing to read and this working tree. Rust only: there is no JavaScript twin.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::check::{LIVE_STALL, live_base, repo_root, split_base_findings};
use paddock_dev::check::outcome::Outcome;
use paddock_dev::check::tree::Tree;
use paddock_dev::check::{RunOptions, registry, run_checks, run_checks_in};
use std::path::Path;

fn options(root: &Path, app: &str) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::bare(app),
        scope: None,
        only: Some(vec!["C186".into()]),
        files: None,
        today: "2026-11-29".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
    }
}

fn tree_of(files: &[(&str, &str)]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for (rel, text) in files {
        let to = d.path().join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    d
}

const ALLOW: &str = "{\"allow\":[{\"path\":\"x/ok.yml\",\"site\":\"dev.decryptology.net\",\"reason\":\"the project's own registry\"}]}";

/// A host in a workflow and an address and a disk path in code are errors at their lines (blocking since run 9910, ER-41); the
/// listed server, a comment and prose are not findings.
#[test]
fn c186_reports_a_machine_in_code_and_lets_the_listed_server_stand() {
    let tree = tree_of(&[
        ("conformance/c186-allow.json", ALLOW),
        ("x/bad.yml", "jobs:\n  a:\n    runs-on: d-gtr9\n"),
        (
            "x/bad.rs",
            "const R: &str = \"/Volumes/vault-dev/x\";\nconst E: &str = \"172.16.1.220:15000\";\n",
        ),
        ("x/ok.yml", "# d-gtr9 is described here\nimage: dev.decryptology.net/x\n"),
        ("docs/prose-of-a-fixture.md", "d-gtr9 and vault-dev\n"),
    ]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let got: Vec<(&str, usize)> = r.findings.iter().map(|f| (f.file.as_str(), f.line)).collect();
    assert_eq!(got, vec![("x/bad.rs", 1), ("x/bad.rs", 2), ("x/bad.yml", 3)], "{:?}", r.findings);
    assert!(
        r.findings[0].message.contains("a disk") && r.findings[0].fix.contains("configuration"),
        "{:?}",
        r.findings
    );
    assert_eq!((r.errors(), r.warnings()), (3, 0));
}

/// A server site that is not in the list is a warning that names the allow file.
#[test]
fn c186_an_unlisted_server_site_is_a_warning() {
    let tree = tree_of(&[
        ("conformance/c186-allow.json", "{\"allow\":[]}"),
        ("x/new.yml", "image: dev.decryptology.net/x\n"),
    ]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    assert_eq!(r.findings.len(), 1, "{:?}", r.findings);
    assert!(r.findings[0].message.contains("c186-allow.json"), "{:?}", r.findings);
    assert_eq!((r.errors(), r.warnings()), (1, 0));
}

/// The positive control (ER-33): the host ran the check over its own planted tree and it saw the planted machine names.
#[test]
fn c186_control_sees_its_planted_machine_names() {
    let tree = tree_of(&[("conformance/c186-allow.json", "{\"allow\":[]}"), ("x/a.rs", "let a = 1;\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let record = &r.runs.iter().find(|x| x.record.check == "C186").expect("a run record").record;
    assert!(record.control, "the control found its planted names");
    assert!(record.probes >= 1, "a file was read");
}

/// "Delete the check": it is in the registry, reserved, and runs from the conformance contract; removing it fails here.
#[test]
fn c186_is_registered_reserved_and_listed() {
    assert!(registry().iter().any(|c| c.id() == "C186"), "C186 is not in the registry");
    let root = repo_root();
    assert!(
        std::fs::read_dir(root.join("conformance/reserved")).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("C186-"))
    );
    let ci = std::fs::read_to_string(root.join("conformance/paddock.ci.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&ci).unwrap();
    assert!(
        v["conformance"]["rust"].to_string().contains("C186"),
        "C186 is not in conformance.rust"
    );
    let gates = std::fs::read_to_string(root.join("docs/gates.toml")).unwrap();
    let t: toml::Table = gates.parse().unwrap();
    let still_report_only = t["report_only"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["id"].as_str() == Some("C186"));
    assert!(
        !still_report_only,
        "C186 is blocking since run 9910: its [[report_only]] entry in docs/gates.toml must be gone"
    );
}

/// "Delete the files": a whole-tree run that reads no code file did not look at anything, which is never a pass.
#[test]
fn c186_without_code_is_not_measured() {
    let tree = tree_of(&[("conformance/c186-allow.json", "{\"allow\":[]}"), ("docs/other.md", "d-gtr9\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    assert!(r.errors() >= 1, "{:?}", r.findings);
}

/// A missing allow file is a check-broken finding, not a pass.
#[test]
fn c186_a_missing_allow_file_is_check_broken() {
    let tree = tree_of(&[("x/a.rs", "let a = 1;\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    assert!(
        r.findings.iter().any(|f| f.outcome == Some(Outcome::CheckBroken)),
        "{:?}",
        r.findings
    );
}

/// This working tree: the check runs over every code file and has no finding (blocking, ER-41). After the ER-62 audit's fixes the
/// machine kind is empty and every server site is listed.
#[test]
fn live_c186_no_code_names_a_development_machine() {
    let root = repo_root();
    let r = paddock_testkit::guarded("the Rust C186 over the live tree", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let tree = Tree::open(&root).with_progress(move || progress.tick());
            let opts = RunOptions {
                base_ref: Some(live_base(&root)),
                ..options(&root, "paddock")
            };
            run_checks_in(&tree, &opts, &registry()).unwrap()
        }
    });
    assert_eq!(r.errors(), 0, "blocking, no error: {:?}", r.findings);
    let (_growth, rest) = split_growth(&r);
    assert!(rest.is_empty(), "a machine or an unlisted server in code: {rest:?}");
}

/// The allow list's findings about its base, and the rest (the check's own kinds). The base is another row's job: a branch that adds the list has
/// nothing to compare with and needs the user's approval for the inventory (ER-46), and a checkout without a merge base (a shallow, sparse CI
/// checkout on main, nightlies 9578 and 9661) cannot measure growth at all and says so, as a note that is not a finding about the code
/// (`check::split_base_findings`, told by the typed marker `Finding::base`).
fn split_growth(
    r: &paddock_dev::check::RunResult,
) -> (
    Vec<&paddock_dev::check::finding::Finding>,
    Vec<&paddock_dev::check::finding::Finding>,
) {
    split_base_findings(r)
}

/// Nightly 9578 (job 56989): a checkout whose target ref is missing. The live test judges the machine and server kinds only; the missing base
/// is reported as not measured at the list and is never a finding about code, and the run still has no error (report-only).
#[test]
fn c186_a_checkout_without_the_target_ref_reports_the_base_as_not_measured_and_nothing_about_code() {
    let tree = tree_of(&[("conformance/c186-allow.json", "{\"allow\":[]}"), ("x/ok.rs", "fn main() {}\n")]);
    git(tree.path(), &["init", "-q", "-b", "main"]);
    git(tree.path(), &["add", "."]);
    git(
        tree.path(),
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "-m",
            "base",
        ],
    );
    let o = RunOptions {
        base_ref: None,
        ..options(tree.path(), "fixture")
    };
    let r = run_checks(&o, &registry()).unwrap();
    assert_eq!(r.errors(), 0, "{:?}", r.findings);
    let (growth, rest) = split_growth(&r);
    assert!(rest.is_empty(), "no finding about code: {rest:?}");
    assert_eq!(growth.len(), 1, "the missing base is reported, not hidden: {:?}", r.findings);
    assert_eq!(
        growth[0].base,
        Some(paddock_dev::check::finding::BaseFinding::Note),
        "{:?}",
        growth[0]
    );
}

/// Nightly 9661: a one-commit checkout (no merge base) whose code ALSO names a machine. The shared split puts the base note apart and
/// leaves the check's own finding, so a live test cannot be red for the note and cannot be green over the finding. The positive control:
/// a finding that only repeats the note's words is not a note (the marker is typed, never the text, ER-42).
#[test]
fn c186_with_no_merge_base_the_note_is_split_off_and_the_own_finding_stays() {
    let tree = tree_of(&[
        ("conformance/c186-allow.json", "{\"allow\":[]}"),
        ("x/bad.rs", "const R: &str = \"/Volumes/vault-dev/x\";\n"),
    ]);
    git(tree.path(), &["init", "-q", "-b", "main"]);
    git(tree.path(), &["add", "."]);
    git(
        tree.path(),
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "-m",
            "only",
        ],
    );
    let o = RunOptions {
        base_ref: None,
        ..options(tree.path(), "fixture")
    };
    let r = run_checks(&o, &registry()).unwrap();
    let (notes, own) = split_base_findings(&r);
    assert_eq!(notes.len(), 1, "{:?}", r.findings);
    assert!(
        notes[0].message.contains("shrink-only rule is not enforced here"),
        "{}",
        notes[0].message
    );
    let got: Vec<(&str, usize)> = own.iter().map(|f| (f.file.as_str(), f.line)).collect();
    assert_eq!(got, vec![("x/bad.rs", 1)], "the check's own finding is reported: {:?}", r.findings);
    let lookalike = paddock_dev::check::finding::Finding::warn(
        "C186",
        62,
        "x/bad.rs",
        1,
        "the baseline's shrink-only rule is not enforced here: copied words",
        "none",
    );
    let both = [lookalike];
    let (notes, own) = super::check::split_base_findings_of(&both);
    assert!(
        (notes.len(), own.len()) == (0, 1),
        "a finding that only reads like the note stays the check's own"
    );
}

fn git(root: &Path, args: &[&str]) {
    let out = paddock_dev::git_env::git().args(args).current_dir(root).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// Nightly 9555: a CI host's checkout holds `tools/paddock-dev/.cargo/ci.toml`, which `ci build-folder` writes (git-ignored) and which names that
/// machine's disk. The check judges what git tracks, not what the file system holds: an ignored and an untracked file naming a machine are not read,
/// and the same text in a tracked file is (the positive control: without it a check that read nothing would pass).
#[test]
fn c186_reads_the_files_git_tracks_and_not_an_ignored_or_untracked_one() {
    let tree = tree_of(&[
        ("conformance/c186-allow.json", "{\"allow\":[]}"),
        (".gitignore", "/ignored/\n"),
        ("tracked/bad.toml", "[build]\ntarget-dir = '/Volumes/vault-dev/ci/target'\n"),
        ("ignored/ci.toml", "[build]\ntarget-dir = '/Volumes/vault-dev/ci/target'\n"),
        ("untracked/ci.toml", "[build]\ntarget-dir = '/Volumes/vault-dev/ci/target'\n"),
    ]);
    git(tree.path(), &["init", "-q"]);
    git(
        tree.path(),
        &["add", ".gitignore", "conformance/c186-allow.json", "tracked/bad.toml"],
    );
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    // (a repository with no commit has no merge base, so the allow list's growth guard says so about its own file: a base note, not this test's question)
    let (_notes, own) = split_base_findings(&r);
    let got: Vec<(&str, usize)> = own.iter().map(|f| (f.file.as_str(), f.line)).collect();
    assert_eq!(got, vec![("tracked/bad.toml", 2)], "{:?}", r.findings);
}

/// The check's own source names the machines it reports; the engine leaves findings in it out (`own_source_is_not_judged`), and the same
/// text in another file is still found.
#[test]
fn c186_its_own_source_is_not_judged_and_the_same_text_elsewhere_is() {
    let text = "const R: &str = \"/Volumes/vault-dev/x\";\n";
    let tree = tree_of(&[
        ("conformance/c186-allow.json", ALLOW),
        ("tools/paddock-dev/src/check/c186.rs", text),
        ("x/other.rs", text),
    ]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let got: Vec<&str> = r.findings.iter().map(|f| f.file.as_str()).filter(|f| !f.is_empty()).collect();
    assert!(got.contains(&"x/other.rs"), "{:?}", r.findings);
    assert!(!got.contains(&"tools/paddock-dev/src/check/c186.rs"), "{:?}", r.findings);
}
