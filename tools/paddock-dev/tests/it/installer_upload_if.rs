//! The installers are uploaded as artifacts outside a scheduled run, and in a tag rehearsal (docs/ci-schedules.md, "Installers in
//! scheduled runs"). The two `if:` conditions (app-release.yml, debrief.yml) are read through the YAML parser and evaluated for a schedule,
//! a schedule with the rehearsal, a dispatch and a tag (ER-42, ER-33).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use yaml_rust2::{Yaml, YamlLoader};

/// Evaluates the small `${{ }}`-free expression language those conditions use: `==`, `!=`, `||`, `&&`, quoted strings, `true`, `false`
/// and the two contexts `github.event_name` and `inputs.rehearsal`. Anything else panics, so a condition it cannot read is never a pass.
fn eval(expr: &str, event: &str, rehearsal: bool) -> bool {
    let or = |e: &str| e.split("||").any(|part| and(part, event, rehearsal));
    fn and(part: &str, event: &str, rehearsal: bool) -> bool {
        part.split("&&").all(|cmp| {
            let (op, l, r) = if let Some((l, r)) = cmp.split_once("!=") {
                (false, l, r)
            } else if let Some((l, r)) = cmp.split_once("==") {
                (true, l, r)
            } else {
                panic!("cannot read the condition part `{cmp}`")
            };
            let value = |t: &str| match t.trim() {
                "github.event_name" => event.to_string(),
                "inputs.rehearsal" => rehearsal.to_string(),
                "true" | "false" => t.trim().to_string(),
                q if q.starts_with('\'') && q.ends_with('\'') => q[1..q.len() - 1].to_string(),
                other => panic!("cannot read `{other}`"),
            };
            (value(l) == value(r)) == op
        })
    }
    or(expr.trim())
}

/// The `if:` of the step that uploads the installers (`gitea-upload-artifact` whose artifact has exactly this name) in a workflow.
fn upload_condition(text: &str, name_marker: &str) -> String {
    let docs = YamlLoader::load_from_str(text).unwrap();
    let Yaml::Hash(jobs) = &docs[0]["jobs"] else { panic!("no jobs") };
    for (_, job) in jobs {
        for step in job["steps"].as_vec().into_iter().flatten() {
            let uses = step["uses"].as_str().unwrap_or("");
            if uses.contains("gitea-upload-artifact") && step["with"]["name"].as_str().is_some_and(|n| n == name_marker) {
                return step["if"]
                    .as_str()
                    .unwrap_or_else(|| panic!("the installer upload has no `if`"))
                    .to_string();
            }
        }
    }
    panic!("no installer upload named `{name_marker}`");
}

fn read(name: &str) -> String {
    crate::workflow_steps::workflows().into_iter().find(|(n, _)| n == name).unwrap().1
}

fn uploads(expr: &str) -> [bool; 4] {
    [
        eval(expr, "schedule", false),
        eval(expr, "schedule", true),
        eval(expr, "workflow_dispatch", false),
        eval(expr, "push", false),
    ]
}

#[test]
fn the_installers_are_not_uploaded_in_a_scheduled_run_but_in_a_rehearsal_a_dispatch_and_a_tag() {
    for (file, marker) in [
        ("app-release.yml", "${{ inputs.app-id }}-${{ runner.os }}"),
        ("debrief.yml", "debrief-${{ runner.os }}"),
    ] {
        let cond = upload_condition(&read(file), marker);
        assert_eq!(
            uploads(&cond),
            [false, true, true, true],
            "{file}: `{cond}` for schedule, schedule+rehearsal, dispatch, tag"
        );
    }
}

#[test]
fn positive_control_the_evaluator_tells_a_dropped_rehearsal_clause_and_an_unconditional_upload() {
    assert_eq!(uploads("github.event_name != 'schedule'"), [false, false, true, true]);
    assert_eq!(
        uploads("github.event_name != 'schedule' || inputs.rehearsal == true"),
        [false, true, true, true]
    );
    assert_eq!(uploads("true == true"), [true, true, true, true]);
}
