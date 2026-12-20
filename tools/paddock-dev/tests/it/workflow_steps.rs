//! Two classes of workflow bug that only showed on a night's run (nightly 10242 and debrief.yml 10245), held by reading every workflow
//! through the YAML parser (ER-42), not by text matching:
//! - a job that uses a local action (`./.gitea/actions/...`) before any `actions/checkout` step has no `action.yml` to read ("can't find
//!   'action.yml'"), so a local action is never the first thing a job runs;
//! - the run id and the run number are two numbers (ids 10242, numbers 2736): a command that takes `--run <id>` is never given
//!   `github.run_number`, which the API answers with "resource does not exist".
//!
//! And one of security (ER-54): no step unpacks another job's artifact with an action that lets the archive choose the paths.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::path::{Path, PathBuf};
use yaml_rust2::{Yaml, YamlLoader};

pub(crate) fn workflows() -> Vec<(String, String)> {
    let root: PathBuf = crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let dir = root.join(".gitea/workflows");
    let mut out: Vec<(String, String)> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| is_yaml(p))
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read_to_string(&p).unwrap(),
            )
        })
        .collect();
    out.sort();
    assert!(out.len() > 5, "the scan found only {} workflows: it is broken", out.len());
    out
}

/// Gitea runs both spellings.
fn is_yaml(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "yml" || e == "yaml")
}

/// The steps of every job of a workflow text: `(job id, steps)`.
fn jobs(text: &str) -> Vec<(String, Vec<Yaml>)> {
    let doc = &YamlLoader::load_from_str(text).unwrap()[0];
    let mut out = Vec::new();
    if let Some(map) = doc["jobs"].as_hash() {
        for (id, job) in map {
            out.push((id.as_str().unwrap().to_string(), job["steps"].as_vec().cloned().unwrap_or_default()));
        }
    }
    out
}

/// The jobs of `text` that use a local action before any checkout step: `(job id, the action)`.
pub(crate) fn local_action_before_checkout(text: &str) -> Vec<(String, String)> {
    let mut bad = Vec::new();
    for (id, steps) in jobs(text) {
        let mut checked_out = false;
        for s in &steps {
            let uses = s["uses"].as_str().unwrap_or_default();
            if uses.starts_with("actions/checkout@") {
                checked_out = true;
            } else if uses.starts_with("./.gitea/actions/") && !checked_out {
                bad.push((id.clone(), uses.to_string()));
                break;
            }
        }
    }
    bad
}

/// The `run` scripts of `text` that hand `github.run_number` to a `--run` or `--since-run` option.
pub(crate) fn run_number_as_run_id(text: &str) -> Vec<(String, String)> {
    let mut bad = Vec::new();
    for (id, steps) in jobs(text) {
        for s in &steps {
            let Some(run) = s["run"].as_str() else { continue };
            for line in run.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
                let takes_id = line.contains("--run ") || line.contains("--run=") || line.contains("--since-run");
                if takes_id && line.contains("github.run_number") {
                    bad.push((id.clone(), line.to_string()));
                }
            }
        }
    }
    bad
}

#[test]
fn no_job_uses_a_local_action_before_it_has_checked_out_the_tree() {
    let mut bad = Vec::new();
    for (name, text) in workflows() {
        for (job, action) in local_action_before_checkout(&text) {
            bad.push(format!("{name}: job `{job}` uses {action} before an actions/checkout step"));
        }
    }
    assert!(
        bad.is_empty(),
        "a local action is read from the checkout; add the checkout first (nightly-mark, run 10245):\n{}",
        bad.join("\n")
    );
}

#[test]
fn the_control_sees_a_local_action_before_the_checkout_and_passes_one_after_it() {
    let before = "jobs:\n  a:\n    steps:\n      - uses: ./.gitea/actions/cache-report\n      - uses: actions/checkout@v4\n";
    let after = "jobs:\n  a:\n    steps:\n      - uses: actions/checkout@v4\n      - uses: ./.gitea/actions/cache-report\n";
    assert_eq!(
        local_action_before_checkout(before),
        [("a".to_string(), "./.gitea/actions/cache-report".to_string())]
    );
    assert!(local_action_before_checkout(after).is_empty());
}

#[test]
fn no_workflow_gives_a_run_number_to_a_command_that_takes_a_run_id() {
    let mut bad = Vec::new();
    for (name, text) in workflows() {
        for (job, line) in run_number_as_run_id(&text) {
            bad.push(format!("{name}: job `{job}`: {line}"));
        }
    }
    assert!(
        bad.is_empty(),
        "`--run` takes the run id (github.run_id), not the run number (nightly run 10242):\n{}",
        bad.join("\n")
    );
}

#[test]
fn the_control_sees_a_run_number_given_as_a_run_id() {
    let text = "jobs:\n  a:\n    steps:\n      - run: ./dev plan --escapes --run \"${{ github.run_number }}\"\n      - run: ./dev plan --escapes --run \"${{ github.run_id }}\"\n";
    assert_eq!(run_number_as_run_id(text).len(), 1);
}

/// The one action that may have an artifact in its name: it only uploads. Any version, but pinned to a commit.
const UPLOAD: &str = "ChristopherHX/gitea-upload-artifact@";

/// How many `uses:` of `text` (a workflow or a shared action, at any depth) may unpack an artifact: an entry or an artifact name with `..`
/// then replaces any file of the job, also the script a later step runs with a credential (shown on 2026-12-20 with the pinned
/// ChristopherHX/gitea-download-artifact). So every action with "artifact" in its name counts, whatever it says it does, and so does a local
/// action from outside `.gitea`, which this test would not read. `conformance/ci/receive-artifacts.mjs` takes named entries to paths the
/// caller writes. Not seen: an action that unpacks without saying so in its name, and a `run:` that downloads and unpacks.
fn unpacking_downloads(text: &str) -> usize {
    fn count(node: &Yaml) -> usize {
        match node {
            Yaml::Array(a) => a.iter().map(count).sum(),
            Yaml::Hash(h) => h
                .iter()
                .map(|(k, v)| match (k.as_str(), v.as_str()) {
                    (Some("uses"), Some(uses)) => usize::from(refused(uses)),
                    _ => count(v),
                })
                .sum(),
            _ => 0,
        }
    }
    fn refused(uses: &str) -> bool {
        let pinned = |commit: &str| commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit());
        let upload = uses.strip_prefix(UPLOAD).is_some_and(pinned);
        // `.paddock` is the second checkout of this repository in the release jobs.
        let ours = ["./.gitea/", "./.paddock/.gitea/"].iter().any(|p| uses.starts_with(p)) && !uses.contains("..");
        let unread = uses.starts_with('.') && !ours;
        unread || (uses.to_ascii_lowercase().contains("artifact") && !upload)
    }
    YamlLoader::load_from_str(text).unwrap().iter().map(count).sum()
}

/// Every YAML file below `dir`, by its path from `root`.
fn yaml_below(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
    for path in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
        if path.is_dir() {
            yaml_below(root, &path, out);
        } else if is_yaml(&path) {
            let name = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            out.push((name, std::fs::read_to_string(&path).unwrap()));
        }
    }
}

/// The places not converted yet, each with the branch that does it; the list goes with the last of them. This test sees a new step that has no
/// entry and an entry that has no step. It does not see both added together: that is the review's to refuse.
const UNPACKING: [(&str, usize, &str); 5] = [
    ("app-release.yml", 2, "with the signing job of its own (decision 819 of 2026-12-20)"),
    ("debrief.yml", 1, "with the signing job of its own (decision 819 of 2026-12-20)"),
    (
        "shell-demo-release.yml",
        1,
        "fix/release-downloads, right after fix/ci-app-legs-token",
    ),
    // Its files could replace `publish.mjs`, which runs with RELEASE_TOKEN: no throttle tag before that branch.
    (
        "throttle-release.yml",
        1,
        "fix/release-downloads, right after fix/ci-app-legs-token",
    ),
    (
        "workbench-demo-release.yml",
        1,
        "fix/release-downloads, right after fix/ci-app-legs-token",
    ),
];

#[test]
fn artifacts_are_received_by_name_and_never_unpacked_where_they_like() {
    let root: PathBuf = crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let mut files = Vec::new();
    yaml_below(&root, &root.join(".gitea"), &mut files);
    files.sort();
    for known in [".gitea/workflows/ci.yml", ".gitea/actions/job-record/action.yml"] {
        assert!(files.iter().any(|(f, _)| f == known), "{known} was not read: the scan is broken");
    }
    let found: Vec<(String, usize)> = files
        .iter()
        .map(|(f, t)| (f.trim_start_matches(".gitea/workflows/").to_string(), unpacking_downloads(t)))
        .filter(|(_, n)| *n > 0)
        .collect();
    let listed: Vec<(String, usize)> = UNPACKING.iter().map(|(f, n, _)| (f.to_string(), *n)).collect();
    assert_eq!(
        found, listed,
        "use conformance/ci/receive-artifacts.mjs; a converted place leaves the list"
    );
}

#[test]
fn the_control_sees_every_spelling_of_an_unpacking_download() {
    let pinned = "75635f32b4c1c41c4b3d64e8f85210112ed4c9c7";
    let job = |uses: &str| unpacking_downloads(&format!("jobs:\n  a:\n    steps:\n      - uses: {uses}\n"));
    for bad in [
        format!("ChristopherHX/gitea-download-artifact@{pinned}"),
        format!("actions/upload-artifact/merge@{pinned}"),
        format!("someone/fetch-artifacts@{pinned}"),
        format!("someone/Get-ARTIFACT@{pinned}"),
        format!("ChristopherHX/gitea-upload-artifact/merge@{pinned}"),
        "ChristopherHX/gitea-upload-artifact@v4".to_string(),
        "./tools/unpack".to_string(),
        "./.gitea/actions/../../tools/unpack".to_string(),
    ] {
        assert_eq!(job(&bad), 1, "{bad}");
    }
    assert_eq!(job(&format!("{UPLOAD}{pinned}")), 0);
    assert_eq!(job("./.gitea/actions/job-record"), 0);
    assert_eq!(job("./.paddock/.gitea/actions/keychain"), 0);
    let action = format!("runs:\n  steps:\n    - uses: a/download-artifact@{pinned}\n    - uses: actions/download-artifact@v4\n");
    assert_eq!(unpacking_downloads(&action), 2);
    let reused = format!("jobs:\n  a:\n    uses: someone/flows/.gitea/workflows/artifacts.yml@{pinned}\n");
    assert_eq!(unpacking_downloads(&reused), 1);
}

#[test]
fn the_scan_reads_both_spellings_and_nested_actions() {
    let dir = tempfile::tempdir().unwrap();
    for file in [
        "workflows/a.yaml",
        "actions/one/action.yml",
        "actions/group/two/action.yaml",
        "actions/one/run.sh",
    ] {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "runs: {}\n").unwrap();
    }
    let mut files = Vec::new();
    yaml_below(dir.path(), dir.path(), &mut files);
    files.sort();
    let names: Vec<&str> = files.iter().map(|(f, _)| f.as_str()).collect();
    assert_eq!(
        names,
        ["actions/group/two/action.yaml", "actions/one/action.yml", "workflows/a.yaml"]
    );
}
