//! Decision 930 of 2026-12-23: `.gitea/workflows/installers.yml` read as a parsed file, never as text (ER-33). What each test names is what
//! turns it red when broken. The `settled` job's shell step is run for real: only a named job that PASSED is proof, so every wrong
//! shape of the plan's outputs must fail it, also an empty output (run 11180: the runner dropped the plan's output).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::workflow_steps::parse;
use std::path::{Path, PathBuf};
use yaml_rust2::Yaml;

fn root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

fn text() -> String {
    std::fs::read_to_string(root().join(".gitea/workflows/installers.yml")).unwrap()
}

fn doc() -> Yaml {
    parse(&text())
}

fn keys(y: &Yaml) -> Vec<String> {
    y.as_hash()
        .map(|h| h.keys().filter_map(|k| k.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// Test 14: the triggers, the concurrency group, the permissions and the secrets. Each assertion is red when its line is changed.
#[test]
fn the_file_has_the_triggers_the_group_and_the_permissions_the_decision_names() {
    let d = doc();
    // `on` is a YAML 1.1 boolean in some readers; ours keeps the key text.
    let on = &d["on"];
    assert_eq!(
        keys(on),
        ["push", "schedule", "workflow_dispatch"],
        "no tag, no pull request, no workflow_call: {}",
        text()
    );
    assert_eq!(on["push"]["branches"][0].as_str(), Some("main"));
    assert!(
        on["push"]["tags"].is_badvalue(),
        "no tag trigger: a tag builds through <app>-release.yml"
    );
    assert_eq!(
        on["schedule"][0]["cron"].as_str(),
        Some("43 23 * * *"),
        "07:43 local, after the nightly's longest end"
    );
    assert_eq!(
        d["concurrency"]["group"].as_str(),
        Some("installers-${{ github.ref }}-${{ github.event_name }}"),
        "a branch run never queues in front of main's, a push never pushes out the daily run"
    );
    assert_eq!(d["concurrency"]["cancel-in-progress"].as_bool(), Some(false));
    assert_eq!(d["permissions"]["contents"].as_str(), Some("read"));
    assert!(
        d["permissions"]["actions"].is_badvalue(),
        "the workflow's own permissions are read-only"
    );
    assert_eq!(
        d["jobs"]["plan"]["permissions"]["actions"].as_str(),
        Some("read"),
        "only plan reads the runs"
    );
    for job in ["bundle", "settled"] {
        assert!(
            d["jobs"][job]["permissions"].is_badvalue(),
            "{job} takes the workflow's read-only token"
        );
    }
    // The runs of other branches are never read as main's: the file itself holds no write permission anywhere.
    assert!(!text().contains(": write"), "a write permission");
}

/// Test 14: the Windows slot is held once per job, so there is no `max-parallel` (SIZING_ALLOWED stays as it is), and no job but `plan` has a
/// secret. A secret in the build job would reach package code (ER-54).
#[test]
fn no_max_parallel_and_no_secret_outside_the_plan_job() {
    let t = text();
    assert!(
        !t.contains("max-parallel"),
        "one job per runner builds the apps one after the other: no limit is needed"
    );
    let d = doc();
    let secrets = |job: &str| format!("{:?}", d["jobs"][job]).matches("secrets.").count();
    assert_eq!((secrets("bundle"), secrets("settled")), (0, 0), "the build job holds no secret");
    assert!(
        secrets("plan") > 0,
        "positive control: the plan job does read its token, so the count sees secrets at all"
    );
    assert_eq!(
        d["jobs"]["bundle"]["env"]["PADDOCK_DEV_DOWNLOAD"].as_str(),
        Some("${{ startsWith(github.ref, 'refs/tags/') && '0' || 'local' }}"),
        "the tag rule, else the local cache: no download, no read credential"
    );
}

/// Test 14: the yield question stands in `plan` only, and only for `push`; no leg asks it (a leg that yields ends green and built nothing).
#[test]
fn the_yield_question_is_asked_in_the_plan_job_only_and_only_for_a_push() {
    let d = doc();
    let asks = |job: &str| format!("{:?}", d["jobs"][job]).contains("schedule-skip");
    assert!(asks("plan"), "positive control: the plan job asks");
    assert!(!asks("bundle") && !asks("settled"), "no other job asks");
    let step = d["jobs"]["plan"]["steps"]
        .as_vec()
        .unwrap()
        .iter()
        .find(|s| s["id"].as_str() == Some("yield"))
        .expect("the yield step");
    // The one shared action, under this workflow's own name, for a push only (the daily run and a dispatch never give way).
    assert_eq!(step["uses"].as_str(), Some("./.gitea/actions/schedule-skip"));
    assert_eq!(step["with"]["workflow"].as_str(), Some("installers.yml"));
    assert_eq!(step["with"]["only-event"].as_str(), Some("push"));
    // The next steps run only when this run did not yield.
    let owed = d["jobs"]["plan"]["steps"]
        .as_vec()
        .unwrap()
        .iter()
        .find(|s| s["id"].as_str() == Some("owed"))
        .unwrap();
    assert_eq!(owed["if"].as_str(), Some("${{ steps.yield.outputs.skip != 'true' }}"));
}

/// The `bundle` job has exactly the slots the planner fills: a slot is a step `Installers of <app>` per `matrix.app<n>`, and `plan_ci::SLOTS` is
/// their number. A third slot in the planner without a step would drop an app silently; the planner refuses it, and this test refuses the reverse.
#[test]
fn the_bundle_job_has_one_step_per_planned_slot_and_names_the_app() {
    let d = doc();
    let steps = d["jobs"]["bundle"]["steps"].as_vec().unwrap();
    let slots: Vec<&Yaml> = steps
        .iter()
        .filter(|s| s["uses"].as_str() == Some("./.gitea/actions/bundle-build"))
        .collect();
    assert_eq!(slots.len(), paddock_dev::plan_ci::SLOTS, "one bundle-build step per slot");
    for (i, s) in slots.iter().enumerate() {
        let n = i + 1;
        assert_eq!(
            s["name"].as_str(),
            Some(format!("Installers of ${{{{ matrix.app{n} }}}}").as_str()),
            "a red names the app"
        );
        assert_eq!(s["with"]["app"].as_str(), Some(format!("${{{{ matrix.app{n} }}}}").as_str()));
        assert_eq!(
            s["with"]["bundles"].as_str(),
            Some(format!("${{{{ matrix.bundles{n} }}}}").as_str())
        );
        assert_eq!(
            s["with"]["sidecars"].as_str(),
            Some(format!("${{{{ matrix.sidecars{n} }}}}").as_str())
        );
    }
    assert!(slots[0]["if"].is_badvalue(), "the first slot always runs");
    assert_eq!(
        slots[1]["if"].as_str(),
        Some("${{ matrix.app2 != '' }}"),
        "an empty slot is skipped"
    );
    let setup = steps
        .iter()
        .position(|s| s["uses"].as_str() == Some("./.gitea/actions/bundle-setup"))
        .expect("one setup");
    let first = steps
        .iter()
        .position(|s| s["uses"].as_str() == Some("./.gitea/actions/bundle-build"))
        .unwrap();
    assert!(setup < first, "the setup runs once, before the first app");
    assert_eq!(
        steps
            .iter()
            .filter(|s| s["uses"].as_str() == Some("./.gitea/actions/bundle-setup"))
            .count(),
        1
    );
    let release = steps
        .iter()
        .find(|s| s["uses"].as_str() == Some("./.gitea/actions/job-isolation"))
        .expect("the slot is released");
    assert_eq!(release["if"].as_str(), Some("always()"), "whatever happened");
    // The job-record names the job exactly as the job does (ci_job_model's convention).
    let record = steps
        .iter()
        .find(|s| s["uses"].as_str() == Some("./.gitea/actions/job-record"))
        .unwrap();
    assert_eq!(record["with"]["job-name"].as_str(), d["jobs"]["bundle"]["name"].as_str());
}

/// The `run:` of the step of `settled`, run with `bash` under the given plan outputs.
fn settled(any: &str, legs: &str, bundle: &str) -> (bool, String) {
    let d = doc();
    let step = &d["jobs"]["settled"]["steps"][0];
    let script = step["run"].as_str().unwrap();
    let out = paddock_testkit::TestCommand::new("bash")
        .args(["-c", script])
        .env("ANY", any)
        .env("LEGS", legs)
        .env("BUNDLE", bundle)
        .output()
        .unwrap();
    (
        out.status.success(),
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
    )
}

/// Test 3: `settled` passes in exactly two cases and fails in every other, also with an empty output and with due legs whose job was skipped.
/// Positive controls first (both passing shapes), then every wrong shape.
#[test]
fn settled_passes_only_when_nothing_was_due_or_every_due_leg_succeeded() {
    assert!(settled("false", "[]", "skipped").0, "nothing due, bundle skipped");
    assert!(
        settled("true", r#"[{"os":"x"}]"#, "success").0,
        "something due, every leg succeeded"
    );
    for (any, legs, bundle, why) in [
        ("true", r#"[{"os":"x"}]"#, "skipped", "due legs whose job was skipped"),
        ("true", r#"[{"os":"x"}]"#, "failure", "a failed leg"),
        ("true", r#"[{"os":"x"}]"#, "cancelled", "a cancelled leg"),
        ("true", "", "success", "an empty legs output (the runner dropped it)"),
        ("true", "[]", "success", "due, but no leg"),
        ("", "", "", "every output empty"),
        ("", "", "skipped", "the plan's outputs dropped"),
        ("false", "[]", "success", "nothing due but a bundle job ran"),
        ("false", "[]", "", "nothing due and no result"),
        ("false", r#"[{"os":"x"}]"#, "skipped", "nothing due but legs"),
        ("true", r#"[{"os":"x"}]"#, "", "no result of the bundle job"),
    ] {
        let (ok, log) = settled(any, legs, bundle);
        assert!(!ok, "{why} must not settle: {log}");
        assert!(
            log.contains("installers not settled"),
            "{why}: the failure says what to read: {log}"
        );
    }
}

/// `settled` runs only when the plan succeeded and did not yield, and never counts a cancelled run: its `if:` is what keeps a yielded run
/// from being read as proof (the review's P1 1: a yielded run is green in the server's eyes).
#[test]
fn settled_does_not_run_for_a_failed_plan_a_yielded_run_or_a_cancelled_one() {
    let d = doc();
    let cond = d["jobs"]["settled"]["if"].as_str().unwrap();
    for part in [
        "!cancelled()",
        "needs.plan.result == 'success'",
        "needs.plan.outputs.yielded != 'true'",
    ] {
        assert!(cond.contains(part), "{part} missing from {cond}");
    }
    assert_eq!(
        d["jobs"]["plan"]["outputs"]["yielded"].as_str(),
        Some("${{ steps.yield.outputs.skip }}")
    );
    let needs: Vec<&str> = d["jobs"]["settled"]["needs"]
        .as_vec()
        .unwrap()
        .iter()
        .filter_map(Yaml::as_str)
        .collect();
    assert_eq!(needs, ["plan", "bundle"]);
}
