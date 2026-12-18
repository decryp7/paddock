//! `run-test.yml` takes exactly the inputs `./dev ci run-test` sends (`run_test::INPUTS`, plus the dispatch token), and each one is wired:
//! read by the job through `env:` (never spliced into a script), the count and the filter reach `cargo nextest run --stress-count .. -E ..`
//! under the `ci` profile with no retry, and the artifact has the name the report looks for. Read through the YAML parser, not text
//! matching (ER-42).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::ci_runs::run_test::{ARTIFACT, INPUTS, WORKFLOW};
use yaml_rust2::{Yaml, YamlLoader};

fn workflow() -> String {
    crate::workflow_steps::workflows()
        .into_iter()
        .find(|(name, _)| name == WORKFLOW)
        .unwrap_or_else(|| panic!("{WORKFLOW} is not in .gitea/workflows"))
        .1
}

/// Every string under `y`.
fn strings(y: &Yaml, out: &mut Vec<String>) {
    match y {
        Yaml::String(s) => out.push(s.clone()),
        Yaml::Array(a) => a.iter().for_each(|i| strings(i, out)),
        Yaml::Hash(h) => h.iter().for_each(|(k, v)| {
            strings(k, out);
            strings(v, out);
        }),
        _ => {}
    }
}

/// What is wrong with the wiring of `text`; empty when it is right.
fn problems(text: &str) -> Vec<String> {
    let doc = &YamlLoader::load_from_str(text).unwrap()[0];
    let mut p = Vec::new();
    let declared: Vec<String> = doc["on"]["workflow_dispatch"]["inputs"]
        .as_hash()
        .map(|h| h.keys().filter_map(|k| k.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let mut want: Vec<String> = INPUTS.iter().map(|s| s.to_string()).chain(["dispatch_id".to_string()]).collect();
    want.sort();
    let mut got = declared.clone();
    got.sort();
    if got != want {
        p.push(format!("declared inputs {got:?}, the tool sends {want:?}"));
    }
    if !doc["run-name"].as_str().is_some_and(|r| r.contains("inputs.dispatch_id")) {
        p.push("run-name does not show the dispatch_id (the tool finds its run by it)".into());
    }
    let jobs = doc["jobs"].as_hash().cloned().unwrap_or_default();
    if jobs.len() != 1 {
        p.push(format!("{} jobs; the report reads exactly one", jobs.len()));
    }
    for (_, job) in jobs {
        let mut all = Vec::new();
        strings(&job, &mut all);
        let env = &job["env"];
        for (input, var) in [("workspace", "WORKSPACE"), ("filter", "FILTER"), ("stress", "STRESS")] {
            if env[var].as_str() != Some(&format!("${{{{ inputs.{input} }}}}")) {
                p.push(format!("job env {var} is not the input {input}"));
            }
        }
        if !all.iter().any(|s| s.contains("inputs.os")) {
            p.push("the input os chooses no runner".into());
        }
        let steps = job["steps"].as_vec().cloned().unwrap_or_default();
        for s in &steps {
            if let Some(run) = s["run"].as_str()
                && run.contains("${{")
            {
                p.push(format!(
                    "step {:?} splices an expression into its script; pass it through env:",
                    s["name"].as_str().unwrap_or("?")
                ));
            }
        }
        let nextest: Vec<&str> = steps
            .iter()
            .filter_map(|s| s["run"].as_str())
            .flat_map(str::lines)
            .filter(|l| l.contains("cargo nextest run"))
            .collect();
        match nextest.as_slice() {
            [line] => {
                for want in [
                    "--profile ci",
                    "--retries 0",
                    "--stress-count \"$STRESS\"",
                    "-E \"$FILTER\"",
                    "--no-tests=fail",
                ] {
                    if !line.contains(want) {
                        p.push(format!("the nextest line lacks {want}"));
                    }
                }
            }
            other => p.push(format!("{} nextest lines; one runs the stress", other.len())),
        }
        let uploads: Vec<&Yaml> = steps
            .iter()
            .filter(|s| s["uses"].as_str().is_some_and(|u| u.contains("upload-artifact")))
            .collect();
        if !uploads.iter().any(|s| s["with"]["name"].as_str() == Some(ARTIFACT)) {
            p.push(format!("no step uploads the artifact {ARTIFACT}"));
        }
    }
    p
}

#[test]
fn the_workflow_takes_and_wires_exactly_the_inputs_the_tool_sends() {
    assert_eq!(problems(&workflow()), Vec::<String>::new());
}

#[test]
fn a_missing_input_an_unwired_one_a_spliced_one_and_a_retry_are_found() {
    let real = workflow();
    // Positive controls (ER-33): each break of the real file is seen.
    let cases = [
        (real.replacen("      stress:\n", "      count:\n", 1), "declared inputs"),
        (
            real.replacen("FILTER: ${{ inputs.filter }}", "FILTER: test(=x)", 1),
            "job env FILTER",
        ),
        (real.replacen("--locked --retries 0 ", "--locked ", 1), "--retries 0"),
        (
            real.replacen("-E \"$FILTER\"", "-E \"${{ inputs.filter }}\"", 1),
            "splices an expression",
        ),
        (
            real.replacen(&format!("name: {ARTIFACT}"), "name: results", 1),
            "uploads the artifact",
        ),
    ];
    for (text, want) in cases {
        assert_ne!(text, real, "the break for {want:?} changed nothing: the file moved on");
        let found = problems(&text);
        assert!(found.iter().any(|f| f.contains(want)), "{want:?} not found in {found:?}");
    }
}
