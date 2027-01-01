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
use paddock_dev::ci_files;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use yaml_rust2::{Yaml, YamlLoader};

pub(crate) fn root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

/// Every workflow with its path below the folder: `ci.yml`, `sub/x.yml`.
pub(crate) fn workflows() -> Vec<(String, String)> {
    let out = ci_files::workflows(&root()).unwrap();
    assert!(out.len() > 5, "the scan found only {} workflows: it is broken", out.len());
    out.into_iter().collect()
}

/// Every shared action by its folder (`setup-rust`), read once in a test run. `ci_files::action_name` gives the name a `uses:` stands for.
pub(crate) fn actions() -> &'static BTreeMap<String, Yaml> {
    static ACTIONS: LazyLock<BTreeMap<String, Yaml>> = LazyLock::new(|| {
        let texts = ci_files::actions(&root()).unwrap();
        assert!(texts.len() > 10, "the scan found only {} shared actions: it is broken", texts.len());
        texts.into_iter().map(|(name, text)| (name, parse(&text))).collect()
    });
    &ACTIONS
}

pub(crate) fn parse(text: &str) -> Yaml {
    YamlLoader::load_from_str(text).unwrap().swap_remove(0)
}

/// What of a list of steps, a job's or a shared action's, no test here can read. A reader that meets such a step would pass it over.
pub(crate) fn unread_steps(steps: &Yaml) -> Vec<String> {
    let Some(steps) = steps.as_vec() else {
        return vec!["its steps cannot be read".to_string()];
    };
    let unread = |s: &Yaml| match (s["uses"].as_str(), s["run"].as_str()) {
        (Some(uses), None) if s["run"].is_badvalue() => {
            let ours = ci_files::action_name(uses);
            (!ours.is_none_or(|a| actions().contains_key(a))).then(|| format!("a shared action cannot be read: {uses}"))
        }
        (None, Some(_)) if s["uses"].is_badvalue() => None,
        _ => Some("a step cannot be read: it has not one `uses` or `run` with a text".to_string()),
    };
    steps.iter().filter_map(unread).collect()
}

/// Whether `uses` names a repository called `checkout`, in any case and with or without a server before it.
pub(crate) fn is_checkout(uses: &str) -> bool {
    let low = uses.to_ascii_lowercase();
    let path = low
        .split_once("://")
        .map_or(low.as_str(), |(_, rest)| rest.split_once('/').map_or("", |(_, path)| path));
    let repository = path.split('@').next().unwrap().split('/').nth(1).unwrap_or_default();
    !ci_files::is_local(uses) && repository.trim_end_matches(".git") == "checkout"
}

/// The workflow of ours that `job` calls, by the name of its file.
pub(crate) fn called(job: &Yaml) -> Option<&str> {
    job["uses"].as_str()?.strip_prefix("./.gitea/workflows/")
}

/// `all` with the jobs of app-release.yml in a file of another name, `moved.yml`, where the one `from` is written as `to`. For a test that a
/// check follows jobs that move.
pub(crate) fn move_the_release(all: &mut BTreeMap<String, String>, from: &str, to: &str) {
    let text = all.remove("app-release.yml").unwrap();
    assert_eq!(text.matches(from).count(), 1, "{from}");
    all.insert("moved.yml".into(), text.replace(from, to));
    let call = "uses: ./.gitea/workflows/app-release.yml";
    let callers = all.values().filter(|text| text.contains(call)).count();
    assert!(callers > 0, "nothing calls app-release.yml");
    for text in all.values_mut() {
        *text = text.replace(call, "uses: ./.gitea/workflows/moved.yml");
    }
}

/// Whether a push of a tag starts the workflow: `push` names tags, in any form, or it names no branches either.
pub(crate) fn starts_on_a_tag(name: &str, text: &str) -> bool {
    let push = &parse(text)["on"]["push"];
    let events = paddock_dev::gates::ci::workflow_events(name, text).unwrap_or_else(|e| panic!("{name}: {e}"));
    let named = |key: &str| !push[key].is_badvalue();
    events.contains("push") && (named("tags") || named("tags-ignore") || !(named("branches") || named("branches-ignore")))
}

/// The steps of every job of a workflow text: `(job id, steps)`. Only a job that calls another workflow has none.
fn jobs(text: &str) -> Vec<(String, Vec<Yaml>)> {
    let doc = parse(text);
    let of = |(id, job): (&Yaml, &Yaml)| {
        let id = id.as_str().unwrap().to_string();
        let steps = match job["steps"].as_vec() {
            None if !job["uses"].is_badvalue() => Vec::new(),
            steps => steps.unwrap_or_else(|| panic!("job {id}: its steps cannot be read")).clone(),
        };
        (id, steps)
    };
    doc["jobs"].as_hash().expect("a workflow has jobs").iter().map(of).collect()
}

/// The jobs of `text` that use a local action before any checkout step: `(job id, the action)`.
pub(crate) fn local_action_before_checkout(text: &str) -> Vec<(String, String)> {
    let mut bad = Vec::new();
    for (id, steps) in jobs(text) {
        let mut checked_out = false;
        for s in &steps {
            let uses = s["uses"].as_str().unwrap_or_default();
            if is_checkout(uses) {
                checked_out = true;
            } else if ci_files::is_local(uses) && !checked_out {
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
    for uses in [
        "./.gitea/actions/cache-report",
        "./.paddock/.gitea/actions/cache-report",
        "./tools/x",
    ] {
        let with = |text: &str| local_action_before_checkout(&text.replace("./.gitea/actions/cache-report", uses));
        assert_eq!(with(before), [("a".to_string(), uses.to_string())]);
        assert!(with(after).is_empty());
        assert!(with(&after.replace("actions/checkout@v4", "https://github.com/Actions/Checkout.git@v4")).is_empty());
    }
    // One by repository and tag is downloaded.
    assert!(local_action_before_checkout(&before.replace("./", "owner/repo/").replace("cache-report", "cache-report@v1")).is_empty());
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

#[test]
fn artifacts_are_received_by_name_and_never_unpacked_where_they_like() {
    let files = ci_files::yaml_below(&root().join(".gitea")).unwrap();
    for known in ["workflows/ci.yml", "actions/job-record/action.yml"] {
        assert!(files.contains_key(known), "{known} was not read: the scan is broken");
    }
    let found: Vec<(String, usize)> = files
        .iter()
        .map(|(f, t)| (f.trim_start_matches("workflows/").to_string(), unpacking_downloads(t)))
        .filter(|(_, n)| *n > 0)
        .collect();
    assert_eq!(found, [], "use conformance/ci/receive-artifacts.mjs");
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

/// What `unread_steps` and `starts_on_a_tag` must not pass over.
#[test]
fn a_step_or_a_trigger_in_another_form_is_seen() {
    let unread = |steps: &str| unread_steps(&parse(steps)["steps"]);
    assert_eq!(unread("steps: []\n"), Vec::<String>::new());
    assert_eq!(
        unread("steps: [{ run: x }, { uses: a/b@v1 }, { uses: ./.paddock/.gitea/actions/setup-rust }]\n"),
        Vec::<String>::new()
    );
    let mut missed = Vec::new();
    for bad in [
        "steps: text\n",
        "other: x\n",
        "steps: [text]\n",
        "steps: [{ run: [x] }]\n",
        "steps: [{ uses: [x] }]\n",
        "steps: [{ name: x }]\n",
        "steps: [{ run: x, uses: a/b@v1 }]\n",
        "steps: [{ uses: ./tools/x }]\n",
        "steps: [{ uses: ./.gitea/actions/not-there }]\n",
        "steps: [{ uses: ./.gitea/actions/../../tools }]\n",
        "steps: [{ uses: owner/repo/.gitea/actions/not-there@v1 }]\n",
    ] {
        missed.extend((unread(bad).len() != 1).then_some(bad));
    }
    assert!(missed.is_empty(), "{missed:?}");
    for (on, tag) in [
        ("{ push: { tags: [x] } }", true),
        ("{ push: { tags: x } }", true),
        ("{ push: { tags-ignore: [x] } }", true),
        ("push", true),
        ("[push]", true),
        ("{ push: }", true),
        ("{ push: { paths: [x] } }", true),
        ("{ push: { branches: [main] } }", false),
        ("{ schedule: [{ cron: x }] }", false),
    ] {
        assert_eq!(starts_on_a_tag("x.yml", &format!("on: {on}\njobs: {{}}\n")), tag, "{on}");
    }
}

/// The image of ci.yml's `bundle` job and the legs it comes from. The planner refuses a Linux leg without an image (`plan_ci::bundle_decl`, held by
/// `bundle_due.rs`), so the empty value is only ever a macOS or Windows leg. It passes only in ci.yml,
/// whose `plan` job is the planner, and only from a matrix with `include` and no other key: a list beside it makes legs of its own.
const PLANNED_IMAGE: &str = "matrix.image && format('{0}/{1}/{2}', matrix.registry, github.repository_owner, matrix.image) || ''";
const PLANNED_LEGS: &str = "${{ fromJSON(needs.plan.outputs.bundle_legs) }}";

/// Whether `value` is `(inputs.<name> == '<text>' && '<image>' || '<image>')`, or the same with `matrix.<name>`, with two images of our own registry
/// under a numbered version. Either answer names an image then, also for a leg without that name. The brackets are needed: without them the second image would also be the one of macOS and Windows. Several inputs
/// may ask for the first image, `(inputs.a == 'b' || inputs.a == 'c')`; they need brackets too, because `&&` binds first.
fn is_choice_of_ours(value: &str) -> bool {
    let fixed = |text: &str| {
        let text = text.strip_prefix('\'').and_then(|t| t.strip_suffix('\''));
        text.filter(|t| !t.is_empty() && !t.contains('\'')).map(str::to_owned)
    };
    let ours = |name: &str| {
        let name = fixed(name).and_then(|n| n.strip_prefix(&crate::write_jobs::our_images()).map(str::to_owned));
        let Some((name, version)) = name.as_deref().and_then(|n| n.split_once(":v")) else {
            return false;
        };
        let plain = |c: char| c.is_ascii_lowercase() || c == '-';
        !name.is_empty() && name.chars().all(plain) && !version.is_empty() && version.bytes().all(|b| b.is_ascii_digit())
    };
    let asks = |condition: &str| {
        let Some((input, text)) = condition.split_once(" == ") else {
            return false;
        };
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let name = input.strip_prefix("inputs.").or_else(|| input.strip_prefix("matrix."));
        name.is_some_and(|n| !n.is_empty() && n.chars().all(plain)) && fixed(text).is_some()
    };
    let one_asks = |condition: &str| {
        let several = condition.strip_prefix('(').and_then(|c| c.strip_suffix(')'));
        several.map_or_else(|| asks(condition), |all| all.split(" || ").all(asks))
    };
    let choice = value.strip_prefix('(').and_then(|v| v.strip_suffix(')'));
    let parts = choice
        .and_then(|c| c.split_once(" && "))
        .and_then(|(asked, rest)| Some((asked, rest.split_once(" || ")?)));
    parts.is_some_and(|(asked, (yes, no))| one_asks(asked) && ours(yes) && ours(no))
}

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
        if is_choice_of_ours(value) {
            return true;
        }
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

#[test]
fn every_linux_job_names_its_container() {
    let files = workflows();
    let found: Vec<(&str, String)> = files
        .iter()
        .flat_map(|(f, t)| jobs_without_a_container(f, t).into_iter().map(move |j| (f.as_str(), j)))
        .collect();
    assert_eq!(found, [], "name a container image");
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
    // One image for one workspace or app and another one for the rest (run-test.yml, the job app of ci.yml).
    let ours = crate::write_jobs::our_images();
    let choice = |asked: &str, yes: &str, no: &str| format!("{planned}{}", image(&format!("({asked} && {yes} || {no})")));
    let (asked, four, three) = ("inputs.a == 'b'", format!("'{ours}ci:v4'"), format!("'{ours}ci:v3'"));
    assert_eq!(job(&choice(asked, &four, &three)), 0, "two fixed images");
    let two = "(inputs.a == 'b' || inputs.a == 'c')";
    assert_eq!(job(&choice(two, &four, &three)), 0, "two inputs ask for the first one");
    assert_eq!(job(&choice("matrix.app == 'b'", &four, &three)), 0, "the app of the leg");
    let nested = format!("({asked} && {four} || {three})");
    for bad in [
        choice(asked, &four, "''"),
        choice(asked, "''", &three),
        choice(asked, "inputs.image", &three),
        choice(asked, &four, "inputs.image"),
        choice(asked, &format!("format('{ours}ci:{{0}}', 'v4')"), &three),
        choice(asked, &four, &nested),
        choice(asked, &format!("'{ours}ci:latest'"), &three),
        choice(asked, &four, &format!("'{ours}ci'")),
        choice(asked, &four, &format!("'{ours}ci:v'")),
        choice(asked, &four, &format!("'{ours}ci:vnext'")),
        choice(asked, &format!("'{ours}ci:v4x'"), &three),
        // The same name in the public registry.
        choice(asked, "'paddock-ci:v4'", &three),
        choice(asked, &four, "'a/b:v1'"),
        choice("inputs.a", &four, &three),
        choice("matrix.a", &four, &three),
        choice("inputs.a == inputs.b", &four, &three),
        choice("inputs.a == 'b' || inputs.c == 'd'", &four, &three),
        choice("(inputs.a == 'b' || inputs.c)", &four, &three),
        choice("(inputs.a == 'b' || github.ref == 'c')", &four, &three),
        choice("()", &four, &three),
        choice(two, &four, "''"),
        choice(two, "''", &three),
        // Without its brackets: macOS and Windows would get the second image.
        format!("{planned}{}", image(&format!("{asked} && {four} || {three}"))),
    ] {
        assert_eq!(job(&bad), 1, "{bad}");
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

/// The clock mark is for the tests of the kept clone: a job that set it would bound each phase by the general limit until a mark that never comes.
#[test]
fn no_workflow_or_action_sets_the_clock_mark_of_a_test() {
    let (mut read, mut seen, mut stack) = (0, Vec::new(), vec![root().join(".gitea")]);
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if paddock_testkit::path::is_dir(&path) {
                stack.push(path);
                continue;
            }
            read += 1;
            if String::from_utf8_lossy(&std::fs::read(&path).unwrap()).contains("PADDOCK_KEPT_CLONE_CLOCK_MARK") {
                seen.push(path);
            }
        }
    }
    assert!(read > 20, "only {read} files of .gitea were read");
    assert!(seen.is_empty(), "these set the tests' clock mark: {seen:?}");
}

/// The keys that Gitea 29.0.0 takes on a job that calls another workflow: `callerJobKeys` and `sharedJobKeys` in
/// `pkg/model/workflow_validate.go` of gitea.dev/actionslib v1.8.0. With any other key it starts no run of the whole file.
const CALLING_JOB_KEYS: [&str; 10] = [
    "secrets",
    "uses",
    "with",
    "cache-mode",
    "concurrency",
    "if",
    "name",
    "needs",
    "permissions",
    "strategy",
];

/// The keys of the calling jobs of `text` that the server refuses, as `<job>: <key>`, and how many calling jobs there are.
fn refused_keys(text: &str) -> (Vec<String>, usize) {
    let doc = parse(text);
    let (mut refused, mut calling) = (Vec::new(), 0);
    for (id, job) in doc["jobs"].as_hash().into_iter().flatten() {
        if job["uses"].is_badvalue() {
            continue;
        }
        calling += 1;
        let keys = job
            .as_hash()
            .into_iter()
            .flatten()
            .map(|(key, _)| key.as_str().unwrap_or("a key that is no text"));
        let id = id.as_str().unwrap_or_default();
        refused.extend(keys.filter(|key| !CALLING_JOB_KEYS.contains(key)).map(|key| format!("{id}: {key}")));
    }
    (refused, calling)
}

#[test]
fn a_calling_job_has_only_the_keys_that_the_server_takes() {
    let of = |more: &str| refused_keys(&format!("jobs:\n  a:\n    uses: ./.gitea/workflows/b.yml\n{more}"));
    assert_eq!(of("    needs: [c]\n    if: always()\n"), (vec![], 1));
    for key in ["continue-on-error", "timeout-minutes", "runs-on", "env", "steps"] {
        assert_eq!(of(&format!("    {key}: x\n")), (vec![format!("a: {key}")], 1));
    }
    assert_eq!(refused_keys("jobs:\n  a:\n    runs-on: b\n    timeout-minutes: 5\n"), (vec![], 0));
    let (mut faults, mut calling) = (Vec::new(), 0);
    for (file, text) in workflows() {
        let (refused, jobs) = refused_keys(&text);
        faults.extend(refused.into_iter().map(|fault| format!("{file}: {fault}")));
        calling += jobs;
    }
    assert!(calling > 20, "only {calling} calling jobs were read");
    assert!(
        faults.is_empty(),
        "Gitea 29 starts no run of these files. Next: take the key off the job: {faults:#?}"
    );
}

/// The workflow with the page's job, which the others call.
const PAGE_WORKFLOW: &str = paddock_ci_config::jobs::PAGE_WORKFLOW;

/// What is wrong with the jobs of `text` that bear the name of the job that makes a run's page. The readers of a run leave out the job of that name
/// ([`paddock_dev::ci_runs::client::PAGE_JOB`]): a test job called so could fail and nobody would see it, and a page that fails must not make its
/// run red.
fn page_job_faults(file: &str, text: &str) -> Vec<String> {
    use paddock_dev::ci_runs::client::PAGE_JOB;
    let doc = parse(text);
    let jobs = doc["jobs"].as_hash().into_iter().flatten();
    jobs.filter_map(|(id, job)| {
        let id = id.as_str().unwrap_or_default();
        let name = job["name"].as_str().unwrap_or(id);
        // The one that calls can't say itself that it may fail; the job that it calls says it.
        let may_fail = job["uses"].as_str() == Some(PAGE_WORKFLOW) || job["continue-on-error"].as_bool() == Some(true);
        let page = name == PAGE_JOB && id == "run-page" && may_fail;
        let named = name.contains(PAGE_JOB) || id == "run-page";
        (named && !page).then(|| {
            format!(
                "{file}: job {id}: only the job `run-page` that calls {PAGE_WORKFLOW}, or has `continue-on-error: true` there, is named {PAGE_JOB:?}, and it has no other name"
            )
        })
    })
    .collect()
}

#[test]
fn only_the_job_that_makes_the_page_bears_its_name_and_it_makes_no_run_red() {
    let of = |id: &str, name: &str, optional: &str| {
        let text = format!("jobs:\n  {id}:\n    name: {name}\n{optional}    runs-on: ubuntu-latest\n    steps: []\n");
        page_job_faults("a.yml", &text).len()
    };
    let optional = "    continue-on-error: true\n";
    let calls = format!("    uses: {PAGE_WORKFLOW}\n");
    assert_eq!((of("run-page", "run page", optional), of("ui", "ui", "")), (0, 0));
    assert_eq!(of("run-page", "run page", &calls), 0);
    for (id, name, optional) in [
        ("run-page", "run page", ""),
        ("run-page", "run page", "    continue-on-error: ${{ true }}\n"),
        ("run-page", "run page", "    uses: ./.gitea/workflows/other.yml\n"),
        ("run-page", "the page", optional),
        ("run-page", "the page", &calls),
        ("ui", "run page", &calls),
        ("ui", "run page", optional),
        ("ui", "run page (linux)", optional),
        ("ui", "x / run page", optional),
    ] {
        assert_eq!(of(id, name, optional), 1, "{id}, {name}, {optional:?}");
    }
    let faults: Vec<String> = workflows().iter().flat_map(|(file, text)| page_job_faults(file, text)).collect();
    assert!(faults.is_empty(), "{faults:#?}");
}

/// What the page's job in `text` lacks. A forgotten job in `needs` would end after the page was made, and a page job that a cancelled run ends with it
/// gives no page of the runs that need one most.
fn page_job_gaps(text: &str) -> Vec<String> {
    let doc = parse(text);
    let jobs: Vec<(&str, &Yaml)> = doc["jobs"]
        .as_hash()
        .into_iter()
        .flatten()
        .filter_map(|(id, job)| Some((id.as_str()?, job)))
        .collect();
    let Some((("run-page", page), others)) = jobs.split_first().map(|(first, rest)| (*first, rest)) else {
        return vec!["the first job is not `run-page`".into()];
    };
    let mut gaps = Vec::new();
    let needs: Vec<&str> = page["needs"].as_vec().into_iter().flatten().filter_map(Yaml::as_str).collect();
    let ids: Vec<&str> = others.iter().map(|(id, _)| *id).collect();
    if needs != ids {
        gaps.push(format!("`needs` is {needs:?}, and the other jobs are {ids:?}"));
    }
    let called = &doc["on"]["workflow_call"];
    let mut condition = "always()".to_string();
    if !called.is_badvalue() {
        condition += " && inputs.called != true";
    }
    // A run that only takes over another one's results has nothing to show. When the plan job did not go well there is a page.
    if !doc["jobs"]["plan"]["outputs"]["rerun_jobs"].is_badvalue() {
        condition += " && ((needs.plan.outputs.rerun_jobs || '[\"run-page\"]') != '[]' || needs.plan.result != 'success')";
    }
    if condition != "always()" {
        condition = format!("${{{{ {condition} }}}}");
    }
    if page["if"].as_str() != Some(condition.as_str()) {
        gaps.push(format!("`if` is not {condition}"));
    }
    if !called.is_badvalue() && called["inputs"]["called"]["default"].as_bool() != Some(true) {
        gaps.push("the input `called` is not true by itself".into());
    }
    if page["uses"].as_str() != Some(PAGE_WORKFLOW) {
        gaps.push(format!("it doesn't call {PAGE_WORKFLOW}"));
    }
    let mut secrets = page["secrets"].as_hash().into_iter().flatten();
    let store = "BUILD_INPUTS_TOKEN";
    let own =
        |(name, value): (&Yaml, &Yaml)| name.as_str() == Some(store) && value.as_str() == Some(&format!("${{{{ secrets.{store} }}}}"));
    if !page["secrets"].is_badvalue() && !(secrets.next().is_some_and(own) && secrets.next().is_none()) {
        gaps.push(format!("it is given other secrets than {store}"));
    }
    // The called job gets no more rights than its caller has, and without the second one it can't read its run.
    if page["permissions"]["contents"].as_str() != Some("read") || page["permissions"]["actions"].as_str() != Some("read") {
        gaps.push("`permissions` don't let it read the code and the run".into());
    }
    gaps
}

/// Whether a run can start with the workflow `text` itself, so that nobody else makes a page of it.
fn starts_by_itself(text: &str) -> bool {
    let on = &parse(text)["on"];
    let events: Vec<&Yaml> = match on {
        Yaml::Hash(events) => events.keys().collect(),
        Yaml::Array(events) => events.iter().collect(),
        one => vec![one],
    };
    events.iter().any(|event| event.as_str() != Some("workflow_call"))
}

/// Every run has a page, whichever workflow it is of: one that calls no page is found here when it is written.
#[test]
fn every_workflow_that_starts_by_itself_makes_a_page() {
    let (mut with, mut without) = (0, Vec::new());
    for (file, text) in workflows() {
        if !starts_by_itself(&text) {
            without.push(file);
            continue;
        }
        assert_eq!(page_job_gaps(&text), Vec::<String>::new(), "{file}");
        with += 1;
    }
    assert!(with > 12, "only {with} workflows were read");
    without.sort();
    assert_eq!(without, ["app-fuzz.yml", "app-release.yml", "run-page.yml"]);
}

#[test]
fn a_caller_that_hands_the_page_too_much_or_too_little_is_found() {
    let all = workflows();
    let tag = &all.iter().find(|(file, _)| file == "tag.yml").unwrap().1;
    let secrets = "    secrets:\n      BUILD_INPUTS_TOKEN: ${{ secrets.BUILD_INPUTS_TOKEN }}\n";
    for (from, to, gap) in [
        ("    needs: [check, push]\n", "    needs: [check]\n", "`needs` is"),
        ("    if: always()\n", "", "`if` is not"),
        ("      actions: read\n    uses:", "    uses:", "`permissions`"),
        (secrets, "    secrets: inherit\n", "it is given other secrets"),
        (
            secrets,
            &format!("{secrets}      RELEASE_TOKEN: ${{{{ secrets.RELEASE_TOKEN }}}}\n"),
            "it is given other secrets",
        ),
        (
            "BUILD_INPUTS_TOKEN: ${{ secrets.BUILD_INPUTS_TOKEN }}",
            "BUILD_INPUTS_TOKEN: ${{ secrets.RELEASE_TOKEN }}",
            "it is given other secrets",
        ),
    ] {
        let broken = tag.replacen(from, to, 1);
        assert_ne!(&broken, tag, "{from}");
        let gaps = page_job_gaps(&broken);
        assert!(gaps.len() == 1 && gaps[0].starts_with(gap), "{from}: {gaps:?}");
    }
}

/// The job that the others call: its caller can't say any of this for it.
#[test]
fn the_called_page_job_runs_in_a_cancelled_run_makes_none_red_and_ends_in_time() {
    let all = workflows();
    let (_, text) = all.iter().find(|(file, _)| file == "run-page.yml").unwrap();
    let doc = parse(text);
    // Its callers can't say that they may fail, and our readers take every call of this workflow for one that may (`jobs::PAGE_WORKFLOW`): so
    // each job in it has to say it itself, and there is no other one.
    let jobs: Vec<&str> = doc["jobs"].as_hash().unwrap().keys().filter_map(Yaml::as_str).collect();
    assert_eq!(jobs, ["run-page"]);
    let page = &doc["jobs"]["run-page"];
    assert_eq!(page["name"].as_str(), Some(paddock_dev::ci_runs::client::PAGE_JOB));
    assert_eq!(page["if"].as_str(), Some("always()"));
    assert_eq!(page["continue-on-error"].as_bool(), Some(true));
    // The job's own limit would cancel the whole run (13778), a step's does not (13784): the steps have to end first.
    let limit = |of: &Yaml| of["timeout-minutes"].as_i64().unwrap_or_else(|| panic!("no limit: {of:?}"));
    let steps: i64 = page["steps"].as_vec().unwrap().iter().map(limit).sum();
    assert!(steps > 0 && steps + 3 <= limit(page) && limit(page) <= 15, "{steps}");
    // Of a measurement branch no tool may start in CI but main's, and run-test.yml knows which one that is.
    let exact = |job: &Yaml| job["env"]["PADDOCK_DEV_EXACT_HASH"].as_str().map(str::to_string);
    assert_eq!(exact(page).as_deref(), Some("${{ inputs.tool_hash }}"));
    let (_, run_test) = all.iter().find(|(file, _)| file == "run-test.yml").unwrap();
    let run_test = parse(run_test);
    let handed_on = run_test["jobs"]["run-page"]["with"]["tool_hash"].as_str().map(str::to_string);
    assert_eq!(handed_on, exact(&run_test["jobs"]["run-test"]));
}

#[test]
fn the_pages_job_waits_for_every_other_one_also_in_a_cancelled_run() {
    let all = workflows();
    let ci = all.iter().find(|(file, _)| file == "ci.yml").map(|(_, text)| text.clone()).unwrap();
    assert_eq!(page_job_gaps(&ci), Vec::<String>::new());
    for (from, to, gap) in [
        ("  run-page:\n", "  first: { runs-on: a }\n  run-page:\n", "the first job"),
        ("needs: [plan, app,", "needs: [plan,", "`needs` is"),
        ("always() && inputs.called != true", "!cancelled()", "`if` is not"),
        (" || needs.plan.result != 'success'", "", "`if` is not"),
        ("rerun_jobs || '[\"run-page\"]'", "rerun_jobs || '[]'", "`if` is not"),
        (
            "        type: boolean\n        default: true\n",
            "        type: boolean\n        default: false\n",
            "the input `called`",
        ),
        ("./.gitea/workflows/run-page.yml", "./.gitea/workflows/other.yml", "it doesn't call"),
    ] {
        let broken = ci.replacen(from, to, 1);
        assert_ne!(broken, ci, "{from}");
        let gaps = page_job_gaps(&broken);
        assert!(gaps.len() == 1 && gaps[0].starts_with(gap), "{from}: {gaps:?}");
    }
}
