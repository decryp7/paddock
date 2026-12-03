//! Artifact uploads survive Gitea's artifact service timing out (user decision 242, 2026-12-03; ER-22, ER-26, ER-27, ER-33, ER-42).
//!
//! Every upload names its kind, read through the YAML model (never a text match): a `record` (read only by tools or people) never fails
//! its job, an `essential` upload (a bundle or installer a later job or the release needs) goes through the one shared action, which fails it
//! at once when the runner's results server is down and otherwise judges one try; a failure stays a failure. The checks have positive controls: each broken shape below must be found.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_ci_config::yaml::{Node, parse};
use std::path::{Path, PathBuf};

const WRAPPER: &str = "./.gitea/actions/upload-artifact";
const FORK: &str = "ChristopherHX/gitea-upload-artifact@";
const DOWNLOAD: &str = "ChristopherHX/gitea-download-artifact@";

fn root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(root().join(rel)).unwrap().replace("\r\n", "\n")
}

fn steps_of(job: &Node) -> Vec<&Node> {
    job.get("steps").map(Node::items).unwrap_or_default().iter().collect()
}

/// Every upload step of a workflow file: `(job, uses, step)`. A template runs in an app's own repository, which has no checkout of the
/// shared action, so it may call the fork directly as a `continue-on-error` record.
fn judge_workflow(file: &str, text: &str, template: bool) -> (usize, Vec<String>) {
    let doc = parse(text).unwrap_or_else(|e| panic!("{file}: {e}"));
    let downloads_all = doc.get("jobs").map(Node::entries).unwrap_or_default().iter().any(|(_, j)| {
        steps_of(j)
            .iter()
            .any(|s| s.get_text("uses").is_some_and(|u| u.starts_with(DOWNLOAD)))
    });
    let (mut seen, mut bad) = (0, Vec::new());
    for (job, node) in doc.get("jobs").map(Node::entries).unwrap_or_default() {
        for step in steps_of(node) {
            let Some(uses) = step.get_text("uses") else { continue };
            let with = step.get("with");
            let at = format!("{file} job {job}");
            if uses.starts_with(FORK) {
                seen += 1;
                if !(template && step.get_text("continue-on-error") == Some("true") && step.get_text("timeout-minutes").is_some()) {
                    bad.push(format!("{at}: calls the upload fork directly; use {WRAPPER} with a `kind` (a template may call it only as a bounded `continue-on-error` record)"));
                }
            } else if uses == WRAPPER {
                seen += 1;
                let kind = with.and_then(|w| w.get_text("kind")).unwrap_or("");
                let path = with.and_then(|w| w.get_text("path")).unwrap_or("");
                let must_stay = path.contains("dist/") || with.and_then(|w| w.get_text("if-no-files-found")) == Some("error");
                match kind {
                    "record" if must_stay => bad.push(format!(
                        "{at}: uploads `{path}` as a record, but a bundle (a `dist/` path or `if-no-files-found: error`) is essential"
                    )),
                    "record" | "essential" => {}
                    other => bad.push(format!(
                        "{at}: upload of `{path}` has kind `{other}`: classify it `record` or `essential`"
                    )),
                }
                if kind == "essential" && step.get_text("continue-on-error").is_some() {
                    bad.push(format!("{at}: an essential upload must not be `continue-on-error`"));
                }
                if kind == "essential" && !must_stay && !downloads_all {
                    // An essential upload that nothing reads would be a classification by habit: the file must be one a download step reads.
                    bad.push(format!(
                        "{at}: essential upload of `{path}` but no job of this workflow downloads artifacts"
                    ));
                }
            }
        }
    }
    (seen, bad)
}

/// The shared action's shape (user decision 242): the runner's results server is probed; with it down a record is skipped with one
/// warning and an essential upload fails at once with one error saying to re-run the job; otherwise a record is one bounded
/// non-fatal try and an essential upload is one bounded try judged by a closing step (no in-job retry: a job that cannot reach the
/// server stays that way).
fn judge_wrapper(text: &str) -> Vec<String> {
    let doc = parse(text).unwrap();
    let steps = doc.get("runs").and_then(|r| r.get("steps")).map(Node::items).unwrap_or_default();
    let mut bad = Vec::new();
    let cond = |s: &Node| s.get_text("if").unwrap_or("").to_string();
    let run = |s: &Node| s.get_text("run").unwrap_or("").to_string();
    let forks: Vec<&Node> = steps
        .iter()
        .filter(|s| s.get_text("uses").is_some_and(|u| u.starts_with(FORK)))
        .collect();
    let pins: std::collections::BTreeSet<&str> = forks.iter().filter_map(|s| s.get_text("uses")).collect();
    if pins.len() != 1 {
        bad.push(format!("one pin of the upload fork (ER-26), found {pins:?}"));
    }
    let record: Vec<&&Node> = forks.iter().filter(|s| cond(s).contains("'record'")).collect();
    let essential: Vec<&&Node> = forks.iter().filter(|s| cond(s).contains("'essential'")).collect();
    if record.len() != 1 || essential.len() != 1 {
        bad.push(format!(
            "one record and one essential upload step, found {} and {}",
            record.len(),
            essential.len()
        ));
    }
    for s in record.iter().chain(essential.iter()) {
        let id = s.get_text("id").unwrap_or("?");
        if s.get_text("continue-on-error") != Some("true") {
            bad.push(format!(
                "upload step {id} must be `continue-on-error: true` (a following step judges the outcome)"
            ));
        }
        if s.get_text("timeout-minutes").is_none() {
            bad.push(format!("upload step {id} must have a `timeout-minutes` (a dead service must end)"));
        }
        if !cond(s).contains("PADDOCK_ACTIONS_CACHE_DOWN != '1'") {
            bad.push(format!(
                "upload step {id} must not run when the probe says the results server is down"
            ));
        }
    }
    if !steps
        .iter()
        .any(|s| run(s).contains("dev-tool-cache.sh") && run(s).contains("probe"))
    {
        bad.push("the action must run the results-server probe (conformance/ci/dev-tool-cache.sh probe)".to_string());
    }
    // A record never fails the job: nothing that runs for a record exits non-zero, and each says one ::warning::.
    for s in steps {
        let c = cond(s);
        if c.contains("'record'") && s.get_text("run").is_some() {
            if run(s).lines().any(|l| l.trim_start().starts_with("exit 1")) {
                bad.push("a record step exits 1: a record must never fail the job".to_string());
            }
            if !run(s).contains("::warning::") {
                bad.push("the record's failure and skip steps must say one ::warning::".to_string());
            }
        }
    }
    let skip = steps
        .iter()
        .find(|s| cond(s).contains("'record'") && cond(s).contains("PADDOCK_ACTIONS_CACHE_DOWN == '1'"));
    if skip.is_none() {
        bad.push("a record is skipped at once (with a warning) when the results server is down".to_string());
    }
    let fail_now = steps
        .iter()
        .find(|s| cond(s).contains("'essential'") && cond(s).contains("PADDOCK_ACTIONS_CACHE_DOWN == '1'"));
    match fail_now {
        None => bad.push("an essential upload fails at once when the results server is down".to_string()),
        Some(s) => {
            let r = run(s);
            if !(r.contains("::error::") && r.contains("exit 1") && r.contains("re-run the job")) {
                bad.push(
                    "the essential fail-at-once step must end with one ::error:: line, exit 1 and the next step (re-run the job)"
                        .to_string(),
                );
            }
        }
    }
    let closing = steps.last().expect("steps");
    let closing_run = run(closing);
    if !(closing_run.contains("::error::") && closing_run.contains("exit 1") && cond(closing).contains("'essential'")) {
        bad.push("the last step must end a failed essential upload with one ::error:: line and exit 1 (ER-27)".to_string());
    }
    if !closing_run.contains("Next step") {
        bad.push("the ::error:: line must say the next step (ER-27)".to_string());
    }
    bad
}

fn workflow_files() -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for (dir, template) in [(".gitea/workflows", false), (".gitea/workflow-templates", true)] {
        for e in std::fs::read_dir(root().join(dir)).unwrap() {
            let name = e.unwrap().file_name().to_string_lossy().into_owned();
            if name.ends_with(".yml") || name.ends_with(".yaml") {
                out.push((format!("{dir}/{name}"), template));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn every_upload_is_classified_and_none_calls_the_fork_directly() {
    let (mut seen, mut bad) = (0, Vec::new());
    for (file, template) in workflow_files() {
        let (n, b) = judge_workflow(&file, &read(&file), template);
        seen += n;
        bad.extend(b);
    }
    assert!(seen >= 20, "a positive control: the uploads were read, found {seen}");
    assert!(bad.is_empty(), "{bad:#?}");
    // The only other direct uses of the fork are the shared action and the job record (which is its own non-fatal, bounded record).
    let direct: Vec<String> = std::fs::read_dir(root().join(".gitea/actions"))
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.path().join("action.yml").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| read(&format!(".gitea/actions/{n}/action.yml")).contains(FORK))
        .filter(|n| n != "job-record" && n != "upload-artifact")
        .collect();
    assert!(direct.is_empty(), "actions that call the upload fork directly: {direct:?}");
}

#[test]
fn the_shared_action_keeps_records_non_fatal_and_fails_essential_uploads_at_once_when_the_server_is_down() {
    let bad = judge_wrapper(&read(".gitea/actions/upload-artifact/action.yml"));
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn the_plan_jobs_selection_record_is_a_record_and_the_bundles_are_essential() {
    let ci = parse(&read(".gitea/workflows/ci.yml")).unwrap();
    let plan = ci.get("jobs").and_then(|j| j.get("plan")).expect("plan job");
    let save = steps_of(plan)
        .into_iter()
        .find(|s| s.get("with").and_then(|w| w.get_text("name")) == Some("plan-record"))
        .expect("the plan record step");
    assert_eq!(save.get_text("uses"), Some(WRAPPER));
    assert_eq!(save.get("with").and_then(|w| w.get_text("kind")), Some("record"));
    for (file, name_part) in [
        (".gitea/workflows/app-release.yml", "app-id"),
        (".gitea/workflows/debrief.yml", "debrief-"),
        (".gitea/workflows/throttle-release.yml", "throttle-"),
        (".gitea/workflows/shell-demo-release.yml", "shell-demo"),
        (".gitea/workflows/workbench-demo-release.yml", "workbench-demo"),
    ] {
        let doc = parse(&read(file)).unwrap();
        let essential = doc
            .get("jobs")
            .map(Node::entries)
            .unwrap_or_default()
            .iter()
            .flat_map(|(_, j)| steps_of(j))
            .filter(|s| s.get_text("uses") == Some(WRAPPER))
            .filter(|s| s.get("with").and_then(|w| w.get_text("kind")) == Some("essential"))
            .filter(|s| {
                s.get("with")
                    .and_then(|w| w.get_text("name"))
                    .is_some_and(|n| n.contains(name_part))
            })
            .count();
        assert!(essential >= 1, "{file}: the bundle upload ({name_part}) is essential");
    }
}

const WORKFLOW: &str = "jobs:\n  bundle:\n    steps:\n      - uses: ./.gitea/actions/upload-artifact\n        with:\n          name: b\n          path: dist/*\n          kind: essential\n          if-no-files-found: error\n  report:\n    steps:\n      - uses: ./.gitea/actions/upload-artifact\n        if: failure()\n        with:\n          name: r\n          path: out/report\n          kind: record\n  release:\n    steps:\n      - uses: ChristopherHX/gitea-download-artifact@abc # v4\n";

#[test]
fn positive_control_the_workflow_check_finds_each_broken_shape() {
    let (seen, bad) = judge_workflow("w.yml", WORKFLOW, false);
    assert_eq!((seen, bad.len()), (2, 0), "the good workflow is clean: {bad:?}");
    let cases = [
        ("kind: record\n", "kind: oops\n", "classify it"),
        ("          kind: essential\n", "          kind: record\n", "is essential"),
        ("          kind: essential\n", "", "has kind ``"),
        (
            "uses: ./.gitea/actions/upload-artifact\n        if: failure()",
            "uses: ChristopherHX/gitea-upload-artifact@abc # v4\n        if: failure()",
            "directly",
        ),
        (
            "        with:\n          name: b",
            "        continue-on-error: true\n        with:\n          name: b",
            "must not be `continue-on-error`",
        ),
    ];
    for (from, to, expect) in cases {
        // The first case edits the record, the others the bundle: replace the first match that exists.
        let broken = WORKFLOW.replacen(from, to, 1);
        assert_ne!(broken, WORKFLOW, "the control edits the fixture: {from:?}");
        let (_, bad) = judge_workflow("w.yml", &broken, false);
        assert!(bad.iter().any(|b| b.contains(expect)), "{from:?} -> {to:?} gave {bad:?}");
    }
    // A template may call the fork only as a bounded continue-on-error record.
    let tpl = "jobs:\n  b:\n    steps:\n      - uses: ChristopherHX/gitea-upload-artifact@abc # v4\n        with:\n          name: r\n          path: x\n";
    assert!(!judge_workflow("t.yml", tpl, true).1.is_empty());
    let ok = tpl.replace(
        "        with:",
        "        continue-on-error: true\n        timeout-minutes: 5\n        with:",
    );
    assert!(judge_workflow("t.yml", &ok, true).1.is_empty());
}

#[test]
fn positive_control_the_action_check_finds_each_missing_guard() {
    let real = read(".gitea/actions/upload-artifact/action.yml");
    assert!(judge_wrapper(&real).is_empty());
    let cases = [
        // A record that can fail the job.
        (
            "      id: record\n      if: inputs.kind == 'record' && env.PADDOCK_ACTIONS_CACHE_DOWN != '1'\n      continue-on-error: true\n",
            "      id: record\n      if: inputs.kind == 'record' && env.PADDOCK_ACTIONS_CACHE_DOWN != '1'\n",
            "`continue-on-error: true`",
        ),
        // No timeout on the essential try.
        (
            "      continue-on-error: true\n      timeout-minutes: 30\n",
            "      continue-on-error: true\n",
            "`timeout-minutes`",
        ),
        // The probe removed.
        ("dev-tool-cache.sh\" probe", "dev-tool-cache.sh\" key", "probe"),
        // An upload that still runs with the server down.
        (
            "      if: inputs.kind == 'essential' && env.PADDOCK_ACTIONS_CACHE_DOWN != '1'\n",
            "      if: inputs.kind == 'essential'\n",
            "must not run when the probe",
        ),
        // The skipped record that fails.
        (
            "Next step: re-run the job if the record is needed.\"\n    - name: Upload the record",
            "Next step: x.\"\n        exit 1\n    - name: Upload the record",
            "must never fail the job",
        ),
        // An essential upload that no longer fails at once.
        (
            "Next step: re-run the job; the evidence for the server-side fix is in the probe's output above.\"\n        exit 1\n",
            "Next step: x.\"\n",
            "fail-at-once",
        ),
        // A final failure that no longer fails.
        (
            "a retry inside the job cannot help.\"\n        exit 1\n",
            "a retry inside the job cannot help.\"\n",
            "last step",
        ),
        // The next step dropped from the closing error line.
        ("Next step: re-run the job; a retry", "Look: re-run the job; a retry", "next step"),
    ];
    for (from, to, expect) in cases {
        let broken = real.replacen(from, to, 1);
        assert_ne!(broken, real, "the control edits the action: {from:?}");
        let bad = judge_wrapper(&broken);
        assert!(bad.iter().any(|b| b.contains(expect)), "{from:?} gave {bad:?}");
    }
}
