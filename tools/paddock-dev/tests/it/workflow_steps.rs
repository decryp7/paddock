//! Two classes of workflow bug that only showed on a night's run (nightly 10242 and debrief.yml 10245), held by reading every workflow
//! through the YAML parser (ER-42), not by text matching:
//! - a job that uses a local action (`./.gitea/actions/...`) before any `actions/checkout` step has no `action.yml` to read ("can't find
//!   'action.yml'"), so a local action is never the first thing a job runs;
//! - the run id and the run number are two numbers (ids 10242, numbers 2736): a command that takes `--run <id>` is never given
//!   `github.run_number`, which the API answers with "resource does not exist".
//!
//! And two of security (ER-54): no step unpacks another job's artifact with an action that lets the archive choose the paths, and every Linux
//! job names its container.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::path::{Path, PathBuf};
use yaml_rust2::{Yaml, YamlLoader};

/// Every workflow with its path below the folder: `ci.yml`, `sub/x.yml`.
pub(crate) fn workflows() -> Vec<(String, String)> {
    let root: PathBuf = crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let out = workflows_in(&root.join(".gitea/workflows"));
    assert!(out.len() > 5, "the scan found only {} workflows: it is broken", out.len());
    out
}

fn workflows_in(dir: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    yaml_below(dir, dir, &mut out);
    out.sort();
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
pub(super) fn unpacking_downloads(text: &str) -> usize {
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
pub(crate) fn yaml_below(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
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
/// entry and an entry that has no step. It does not see both added
/// together: until fix/release-downloads compares both lists with the merge base, that is the review's to refuse.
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

/// Gitea lists the folder with everything below it (ListWorkflows, modules/actions/workflows.go, v28.5.0).
#[test]
fn a_workflow_in_a_folder_below_is_read_too() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("sub/deeper")).unwrap();
    for file in ["a.yml", "sub/b.yaml", "sub/deeper/c.yml", "sub/notes.md"] {
        std::fs::write(dir.path().join(file), "jobs: {}\n").unwrap();
    }
    let found = workflows_in(dir.path());
    let names: Vec<&str> = found.iter().map(|(f, _)| f.as_str()).collect();
    assert_eq!(names, ["a.yml", "sub/b.yaml", "sub/deeper/c.yml"]);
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

/// The image of ci.yml's `bundle` job and the legs it comes from. The planner refuses a Linux leg without an image (`plan_ci::bundle_decl`, held by
/// `bundle_due.rs`), so the empty value is only ever a macOS or Windows leg. It passes only in ci.yml,
/// whose `plan` job is the planner, and only from a matrix with `include` and no other key: a list beside it makes legs of its own.
const PLANNED_IMAGE: &str = "matrix.image && format('{0}/{1}/{2}', matrix.registry, github.repository_owner, matrix.image) || ''";
const PLANNED_LEGS: &str = "${{ fromJSON(needs.plan.outputs.bundle_legs) }}";

/// The jobs of `text` that may run on our Linux runner without a container of their own. Such a job runs in the runner's own environment: what
/// an earlier job left there can read its secrets, and what it leaves meets later jobs. `ubuntu-latest` looks like a fresh machine and is none
/// (run 11149). Every job counts, not only one with a secret: the job that leaves something behind needs none. A job passes when it names a
/// container or when every label it can get is written out and is macOS or Windows; what cannot be read here does not pass.
fn jobs_without_a_container(file: &str, text: &str) -> Vec<String> {
    let doc = &YamlLoader::load_from_str(text).unwrap()[0];
    let blank = |v: &Yaml| v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty());
    let names_a_container = |job: &Yaml| {
        let container = &job["container"];
        let image = container.as_str().or(container["image"].as_str()).unwrap_or_default().trim();
        let Some(expression) = image.strip_prefix("${{").and_then(|e| e.strip_suffix("}}")) else {
            return !image.is_empty() && !image.contains("${{");
        };
        // For a matrix: the image on Linux, nothing on the other systems. Our Linux runner has the one label `ubuntu-latest`.
        let value = expression.trim();
        let of_a_matrix = job["runs-on"].as_str() == Some("${{ matrix.os }}");
        if value == PLANNED_IMAGE {
            let matrix = &job["strategy"]["matrix"];
            let only_include = matrix.as_hash().is_some_and(|m| m.len() == 1);
            return file == "ci.yml" && of_a_matrix && only_include && matrix["include"].as_str() == Some(PLANNED_LEGS);
        }
        let value = value
            .strip_prefix("matrix.os == 'ubuntu-latest' && ")
            .filter(|_| of_a_matrix)
            .and_then(|v| v.strip_suffix(" || ''"))
            .unwrap_or(value);
        match value.strip_prefix("inputs.") {
            Some(input) => {
                let input = &doc["on"]["workflow_call"]["inputs"][input];
                input["required"].as_bool() == Some(true) || input["default"].as_str().is_some_and(|d| !d.trim().is_empty())
            }
            None => value.len() > 2 && value.starts_with('\'') && value.ends_with('\'') && value.matches('\'').count() == 2,
        }
    };
    let host = |v: &Yaml| v.as_str().is_some_and(|s| s.starts_with("macos-") || s.starts_with("windows-"));
    let hosts_only = |job: &Yaml| {
        let labels = &job["runs-on"];
        if labels.as_str() != Some("${{ matrix.os }}") {
            return host(labels) || labels.as_vec().is_some_and(|l| !l.is_empty() && l.iter().all(host));
        }
        let matrix = &job["strategy"]["matrix"];
        let (os, include) = (&matrix["os"], &matrix["include"]);
        let listed = os.as_vec().is_some_and(|l| !l.is_empty() && l.iter().all(host));
        let included = include
            .as_vec()
            .is_some_and(|l| !l.is_empty() && l.iter().all(|leg| host(&leg["os"]) || (listed && leg["os"].is_badvalue())));
        (listed && include.is_badvalue()) || (included && (listed || os.is_badvalue()))
    };
    let jobs = doc["jobs"].as_hash().into_iter().flatten();
    jobs.filter(|(_, job)| {
        if job["uses"].as_str().is_some() {
            // The shared workflow's own jobs are read in its file; here only that the caller does not hand it an empty image.
            return blank(&job["with"]["image"]) && !job["with"]["image"].is_badvalue();
        }
        !names_a_container(job) && !hosts_only(job)
    })
    .map(|(id, _)| id.as_str().unwrap_or("?").to_string())
    .collect()
}

/// Known, with the branch that repairs it. As with `UNPACKING`, an entry added together with its job is the review's to refuse.
const NO_CONTAINER: [(&str, &str, &str); 1] = [(
    "throttle-release.yml",
    "release",
    "fix/release-downloads; no throttle tag before it",
)];

#[test]
fn every_linux_job_names_its_container() {
    let files = workflows();
    let found: Vec<(&str, String)> = files
        .iter()
        .flat_map(|(f, t)| jobs_without_a_container(f, t).into_iter().map(move |j| (f.as_str(), j)))
        .collect();
    let listed: Vec<(&str, String)> = NO_CONTAINER.iter().map(|(f, j, _)| (*f, j.to_string())).collect();
    assert_eq!(found, listed, "name a container image; a repaired job leaves the list");
    // Control: the real publish job of dev-tool.yml without its container.
    let text = &files.iter().find(|(f, _)| f == "dev-tool.yml").unwrap().1.replace("\r\n", "\n");
    let at = text.find("\n  publish:\n").unwrap();
    let start = at + text[at..].find("    container:\n").expect("publish names a container");
    let end = start + text[start..].match_indices('\n').nth(1).unwrap().0 + 1;
    let without = format!("{}{}", &text[..start], &text[end..]);
    assert_eq!(jobs_without_a_container("dev-tool.yml", &without), ["publish"]);
}

#[test]
fn the_control_sees_every_job_that_may_be_linux_without_a_container() {
    let files = workflows();
    let ci = &files.iter().find(|(f, _)| f == "ci.yml").unwrap().1.replace("\r\n", "\n");
    let at = ci.find("\n  app:\n").expect("ci.yml has the job app");
    let app = |image: &str| format!("{}{}", &ci[..at], ci[at..].replacen("\n    container: ", image, 1));
    assert_eq!(
        jobs_without_a_container("ci.yml", &app("\n    no-container: ")),
        ["app"],
        "its matrix comes from the plan job"
    );

    let job_in = |file: &str, rest: &str| jobs_without_a_container(file, &format!("jobs:\n  a:\n{rest}    steps: []\n")).len();
    let job = |rest: &str| job_in("ci.yml", rest);
    let matrix = |legs: &str| format!("    runs-on: ${{{{ matrix.os }}}}\n    strategy:\n      matrix:\n        {legs}\n");
    let image = |value: &str| format!("    container: ${{{{ matrix.os == 'ubuntu-latest' && {value} || '' }}}}\n");
    let planned = matrix("include: ${{ fromJSON(needs.plan.outputs.legs) }}");
    let planned_legs = format!("include: {PLANNED_LEGS}");
    let planned_image = format!("    container: ${{{{ {PLANNED_IMAGE} }}}}\n");
    for bad in [
        "    runs-on: ubuntu-latest\n".to_string(),
        format!("{planned}{planned_image}"),
        format!("{}{planned_image}", matrix(&format!("os: [ubuntu-latest]\n        {planned_legs}"))),
        format!("    runs-on: ubuntu-latest\n{planned_image}"),
        format!("{}    container: ${{{{ matrix.image }}}}\n", matrix(&planned_legs)),
        "    runs-on: ubuntu-latest\n    container: ''\n".into(),
        "    runs-on: [ubuntu-latest]\n".into(),
        "    runs-on: [macos-latest, self-hosted]\n".into(),
        "    runs-on: ${{ inputs.os }}\n".into(),
        "    runs-on: ${{ inputs.os }}\n    container: ${{ inputs.image }}\n".into(),
        "    runs-on: ubuntu-latest\n    container: ${{ github.ref }}\n".into(),
        "    uses: ./.gitea/workflows/b.yml\n    with:\n      image: ''\n".into(),
        matrix("os: [ubuntu-latest, windows-latest]"),
        matrix("include: [{ os: macos-latest }, { os: ubuntu-latest }]"),
        matrix("include: [{ os: macos-latest }, { target: a }]"),
        format!("{planned}{}", image("''")),
        format!("    runs-on: ubuntu-latest\n{}", image("'a/b:1'")),
        planned.clone(),
    ] {
        assert_eq!(job(&bad), 1, "{bad}");
    }
    // The same job in another workflow: a job called `plan` there could fill `bundle_legs` itself.
    let planned_job = format!("{}{planned_image}", matrix(&planned_legs));
    assert_eq!((job_in("ci.yml", &planned_job), job_in("dev-tool.yml", &planned_job)), (0, 1));
    for good in [
        "    runs-on: ubuntu-latest\n    container:\n      image: a/b:1\n".to_string(),
        "    runs-on: macos-latest\n".into(),
        "    runs-on: [windows-latest]\n".into(),
        "    uses: ./.gitea/workflows/b.yml\n".into(),
        "    uses: ./.gitea/workflows/b.yml\n    with:\n      image: a/b:1\n".into(),
        matrix("include: [{ os: macos-latest, target: a }, { os: windows-latest, target: b }]"),
        format!("{planned}{}", image("'a/b:1'")),
    ] {
        assert_eq!(job(&good), 0, "{good}");
    }
    let called = |input: &str| {
        jobs_without_a_container("a.yml", &format!(
            "on:\n  workflow_call:\n    inputs:\n      image: {{ type: string{input} }}\njobs:\n  a:\n    runs-on: ubuntu-latest\n    container:\n      image: ${{{{ inputs.image }}}}\n"
        ))
        .len()
    };
    assert_eq!((called(""), called(", default: ''")), (1, 1), "such an image may be empty");
    assert_eq!((called(", required: true"), called(", default: 'a/b:1'")), (0, 0));
}
