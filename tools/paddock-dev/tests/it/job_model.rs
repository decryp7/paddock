//! The job model of ci.yml (`paddock-ci-config`, ADR 0123) against this repository's real workflow, the declared
//! `[ci.jobs]` table and the planner's job table, which stays until ADR 0117's remaining deletion (D12).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_ci_config::jobs::{Declared, JobModel, model};
use paddock_dev::plan_gitea::CI_JOBS;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

fn ci_text() -> String {
    std::fs::read_to_string(root().join(".gitea/workflows/ci.yml"))
        .unwrap()
        .replace("\r\n", "\n")
}

fn declared() -> Declared {
    paddock_dev::repo_inputs::load_job_model_declared(&root()).unwrap()
}

fn real_model() -> JobModel {
    model(&ci_text(), &declared()).unwrap_or_else(|p| panic!("ci.yml models: {p:#?}"))
}

/// The real ci.yml with a job for a workspace that this tool has never heard of: one `[[project]]` is enough to read it.
#[test]
fn a_new_workspace_needs_a_declaration_and_no_new_tool() {
    // The page of the run needs every job.
    let needs = "needs: [plan, app,";
    let real = ci_text();
    assert_eq!(real.matches(needs).count(), 1, "the place that this test changes");
    let ci = real.replace(needs, "needs: [plan, new-place, app,")
        + "\n  new-place:\n    needs: [plan]\n    if: ${{ needs.plan.outputs.new_place == 'true' }}\n    runs-on: ubuntu-latest\n    steps:\n      - run: ./dev ci run new-place fmt\n";
    let inputs = std::fs::read_to_string(root().join("docs/repo-graph.toml")).unwrap();
    let with = format!("{inputs}\n[[project]]\nid = \"new-place\"\nfolder = \"new-place\"\n");
    let model = paddock_dev::run_scope::load_model_from(&ci, &with).unwrap();
    let projects: Vec<&str> = model.job("new-place").unwrap().projects.iter().map(String::as_str).collect();
    assert_eq!(projects, ["new-place"]);
    let undeclared = paddock_dev::run_scope::load_model_from(&ci, &inputs).unwrap_err();
    assert!(undeclared.contains("`new_place`"), "{undeclared}");
}

/// The bridge to ADR 0117 D12: while `CI_JOBS` exists, the model's projects of every job equal it, and both name the same jobs.
#[test]
fn the_models_projects_equal_the_planners_job_table_for_every_job() {
    let m = real_model();
    let table: BTreeSet<&str> = CI_JOBS.iter().map(|(j, _)| *j).collect();
    // The job that reports on the whole run runs for no project, so the table doesn't have it.
    let (whole, of_projects): (Vec<_>, Vec<_>) = m.jobs.iter().partition(|j| j.projects.is_empty());
    assert_eq!(whole.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(), ["run-page"]);
    let modelled: BTreeSet<&str> = of_projects.iter().map(|j| j.id.as_str()).collect();
    assert_eq!(modelled, table, "ci.yml's jobs and plan_gitea::CI_JOBS name the same jobs");
    assert!(modelled.len() >= 10, "a positive control: ci.yml's jobs were read: {modelled:?}");
    for (job, projects) in CI_JOBS {
        let want: BTreeSet<String> = projects.iter().map(|p| p.to_string()).collect();
        assert_eq!(m.job(job).unwrap().projects, want, "the projects of job {job}");
    }
}

/// The tests of the Windows set-up program run once a night: the nightly reaches them only through its one call of ci.yml without an app, where
/// the plan switches them on. The weekly run calls ci.yml for one app at a time, and there the plan leaves them out.
#[test]
fn the_nightly_reaches_the_tests_of_the_windows_set_up_program_once_and_the_weekly_run_never() {
    use paddock_ci_config::jobs::{RunnerJob, runner_jobs};
    let (tests, ci) = ("./.gitea/workflows/setup-windows-tests.yml", "./.gitea/workflows/ci.yml");
    let jobs = |file: &str| -> Vec<RunnerJob> {
        let text = std::fs::read_to_string(root().join(".gitea/workflows").join(file)).unwrap();
        runner_jobs(&text).unwrap()
    };
    let calls = |file: &str, what: &str| -> Vec<RunnerJob> { jobs(file).into_iter().filter(|j| j.uses.as_deref() == Some(what)).collect() };
    assert_eq!(calls("ci.yml", tests).len(), 1);
    for night in ["nightly.yml", "weekly-apps.yml"] {
        assert!(calls(night, tests).is_empty(), "{night}");
    }
    let [nightly] = &calls("nightly.yml", ci)[..] else {
        panic!("the nightly calls ci.yml once")
    };
    let has = |j: &RunnerJob, key: &str| j.with.iter().any(|(k, v)| k == key && !v.is_empty());
    assert!(has(nightly, "os_full") && !has(nightly, "app"), "{nightly:?}");
    assert!(calls("weekly-apps.yml", ci).iter().all(|j| has(j, "app")));
}

/// A positive control (ER-33): a table that differs from the model is seen.
#[test]
fn a_job_table_that_differs_from_the_model_is_seen() {
    let m = real_model();
    let quick = m.job("quick").unwrap();
    assert_ne!(
        quick.projects,
        ["conformance".to_string()].into_iter().collect::<BTreeSet<_>>(),
        "quick also runs for c99"
    );
}

#[test]
fn every_job_but_the_plan_needs_the_plan_and_asks_rerun_jobs_for_itself() {
    let m = real_model();
    for job in &m.jobs {
        // The plan, and an optional job (`continue-on-error: true` on the job: the early Windows tool build) which reads no plan output.
        if job.id == "plan" || job.optional {
            continue;
        }
        assert_eq!(job.needs, ["plan"], "job {}", job.id);
        assert!(job.asks_rerun_jobs, "job {} asks rerun_jobs for itself", job.id);
    }
}

#[test]
fn the_inputs_file_declares_what_no_condition_shows() {
    let d = declared();
    assert_eq!(d.projects["plan"], ["everything"]);
    assert!(d.projects.contains_key("gitleaks") && d.projects.contains_key("quick"));
}

/// The probe that the check sees what it checks (ER-33): on the real tree it reads ci.yml's jobs and the action files, the model builds
/// and the dev tool's restore is found in them, not in a hand list.
#[test]
fn the_check_reads_the_real_tree_and_finds_no_model_problem() {
    let found = paddock_dev::ci_job_model::findings_at(&root()).unwrap();
    let unreadable: Vec<_> = found
        .iter()
        .filter(|f| f.part == paddock_dev::ci_job_model::Part::Unreadable)
        .collect();
    assert!(unreadable.is_empty(), "{unreadable:#?}");
    let actions = std::fs::read_dir(root().join(".gitea/actions"))
        .unwrap()
        .filter_map(|e| {
            let e = e.unwrap();
            std::fs::read_to_string(e.path().join("action.yml"))
                .ok()
                .map(|t| (e.file_name().to_string_lossy().into_owned(), t))
        })
        .collect();
    let derived = paddock_ci_config::jobs::tool_cache_actions(&actions).unwrap();
    assert!(
        derived.contains("dev-tool-cache") && derived.contains("setup-rust"),
        "the actions that restore the dev tool are read from the action files: {derived:?}"
    );
}

/// What the plan job's step asks: it blocks every run, so each finding of any part would stop them all.
#[test]
fn the_check_finds_nothing_on_the_real_tree() {
    let found = paddock_dev::ci_job_model::findings_at(&root()).unwrap();
    assert!(found.is_empty(), "{found:#?}");
}

/// Removal tests (ER-33): the check runs in ci.yml's plan job, and a change that deletes the line fails here.
#[test]
fn the_plan_job_runs_the_check_on_every_run() {
    let ci = ci_text();
    let doc = paddock_ci_config::yaml::parse(&ci).unwrap();
    let plan = doc.get("jobs").unwrap().get("plan").unwrap();
    let step = plan
        .get("steps")
        .unwrap()
        .items()
        .iter()
        .find(|s| s.get_text("run").is_some_and(|r| r.trim() == "./dev ci job-model check"))
        .expect("the plan job has a step that runs `./dev ci job-model check`");
    assert!(
        step.get("if").is_none(),
        "the step runs on every event, whatever the change (ER-41)"
    );
}

/// User decision 172 (2026-11-29): every graded job of ci.yml ends with the `job-record` step, `if: always()`, naming the job as the job
/// names itself. Removal test (ER-33): a job that loses the step, or whose `job-name` drifts from its `name:`, fails here (and as a
/// finding of `ci job-model check`).
#[test]
fn every_graded_job_of_ci_yml_ends_with_its_result_record() {
    let m = real_model();
    // A job that calls a workflow has no steps: the jobs of that workflow write their own.
    let calls: Vec<_> = m.jobs.iter().filter(|j| !j.optional).filter_map(|j| j.calls.as_deref()).collect();
    assert_eq!(calls, ["./.gitea/workflows/setup-windows-tests.yml"]);
    let graded: Vec<_> = m.jobs.iter().filter(|j| !j.optional && j.calls.is_none()).collect();
    assert!(
        graded.len() >= 10 && graded.iter().any(|j| j.id == "plan"),
        "a positive control: the graded jobs were read: {graded:?}"
    );
    for job in graded {
        let r = job
            .result_record
            .as_ref()
            .unwrap_or_else(|| panic!("job {} does not end with `uses: ./.gitea/actions/job-record`", job.id));
        assert!(r.always, "job {}: the record step runs `if: always()`", job.id);
        assert_eq!(
            r.job_name.as_deref(),
            Some(job.name.as_str()),
            "job {}: `job-name` is the job's `name:`",
            job.id
        );
    }
    // The same rule through the check, on the real tree.
    let found = paddock_dev::ci_job_model::findings_at(&root()).unwrap();
    assert!(
        !found.iter().any(|f| f.part == paddock_dev::ci_job_model::Part::Record),
        "{found:#?}"
    );
}

/// The action uploads through the same pinned v4 fork as the plan job's `plan-record`, keeps the record as long as
/// `job_record::RETENTION_DAYS` says, reads no context a composite action does not get (C184), and calls `./dev ci job-record write`
/// with flags the command has.
#[test]
fn the_job_record_action_uploads_through_the_pinned_fork_and_calls_the_command_it_has() {
    use paddock_ci_config::yaml::{Node, parse};
    let ci = parse(&ci_text()).unwrap();
    let plan_upload = ci
        .get("jobs")
        .and_then(|j| j.get("plan"))
        .and_then(|p| p.get("steps"))
        .map(Node::items)
        .unwrap_or_default()
        .iter()
        .find_map(|s| s.get_text("uses").filter(|u| u.starts_with("ChristopherHX/gitea-upload-artifact@")))
        .expect("the plan job's upload step")
        .to_string();
    let text = std::fs::read_to_string(root().join(".gitea/actions/job-record/action.yml"))
        .unwrap()
        .replace("\r\n", "\n");
    let action = parse(&text).unwrap();
    let steps = action.get("runs").and_then(|r| r.get("steps")).map(Node::items).unwrap_or_default();
    let upload = steps
        .iter()
        .find(|s| {
            s.get_text("uses")
                .is_some_and(|u| u.starts_with("ChristopherHX/gitea-upload-artifact@"))
        })
        .expect("the action's upload step");
    assert_eq!(
        upload.get_text("uses"),
        Some(plan_upload.as_str()),
        "the one pinned v4 fork (docs/research/2026-11-ci-artifacts-v4.md)"
    );
    let retention = upload.get("with").and_then(|w| w.get_text("retention-days")).unwrap();
    assert_eq!(retention, paddock_dev::ci_runs::job_record::RETENTION_DAYS.to_string());
    // No `vars`, `secrets`, `needs` or `env` context in any expression of the file (C184, user decision 172).
    for expr in text.split("${{").skip(1).filter_map(|r| r.split("}}").next()) {
        for banned in ["vars.", "secrets.", "needs.", "env."] {
            assert!(
                !expr.contains(banned),
                "the action reads `{banned}` in `{expr}`: a composite action gets no such context"
            );
        }
    }
    // The command line the action runs names only flags the command accepts.
    let run = steps.iter().find_map(|s| s.get_text("run")).expect("the write step");
    let (code, help, _) = {
        let o = crate::dev_bin::command()
            .args(["ci", "job-record", "write", "--help"])
            .output()
            .unwrap();
        (
            o.status.code().unwrap(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::new(),
        )
    };
    assert_eq!(code, 0);
    for flag in run.split_whitespace().filter(|w| w.starts_with("--")) {
        assert!(
            help.contains(flag),
            "the action passes {flag}, which `ci job-record write` does not have:\n{help}"
        );
    }
}

/// User decision 362: on the real ci.yml every upload is declared, the diagnostic records are bounded and never fatal, the results stay fatal.
#[test]
fn every_upload_of_ci_yml_is_declared_and_keeps_the_convention_of_its_kind() {
    let found = paddock_dev::ci_job_model::findings_at(&root()).unwrap();
    let uploads: Vec<_> = found.iter().filter(|f| f.part == paddock_dev::ci_job_model::Part::Upload).collect();
    assert!(uploads.is_empty(), "{uploads:#?}");
    // Positive control: the check sees the uploads of the real file at all (the plan record, the coverage and Spotter's browser logs).
    let text = ci_text();
    assert!(
        text.matches("gitea-upload-artifact@").count() >= 3,
        "ci.yml no longer has its uploads, or the scan cannot see them"
    );
}
