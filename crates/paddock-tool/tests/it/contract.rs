//! The tool contract 1.0 (`CONTRACT.md`) against two compiled plugins: a `report` one and a `wrapper` one.

use paddock_cli::Exit;
use paddock_tool::config::Class;
use paddock_tool::contract::{PluginEnv, check};
use paddock_tool::external::{HANG_LIMIT, run};
use std::path::{Path, PathBuf};

fn report() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_devkit-fixture-report"))
}

fn wrapper() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_devkit-fixture-wrapper"))
}

fn env(json: bool) -> PluginEnv {
    PluginEnv {
        run_id: "run-1".into(),
        log_level: "info".into(),
        log_dir: None,
        json,
        root: "/project".into(),
        config: None,
        mask: vec!["TOKEN".into()],
    }
}

fn go(program: &Path, class: Class, json: bool, args: &[&str]) -> paddock_tool::external::Ended {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    run(
        program,
        class,
        &env(json),
        &args,
        Path::new("."),
        HANG_LIMIT,
    )
    .unwrap()
}

#[test]
fn a_report_plugin_gets_the_contract_environment_and_answers_one_json_object() {
    let e = go(&report(), Class::Report, true, &["a", "b"]);
    assert_eq!(e.code, 0, "{e:?}");
    let r = e.report.expect("one object");
    assert_eq!(r["ok"], true);
    assert_eq!(
        r["args"],
        serde_json::json!(["a", "b"]),
        "the arguments reach it unchanged"
    );
    let seen: std::collections::BTreeMap<String, String> = serde_json::from_value(r["env"].clone())
        .map(|v: Vec<(String, String)>| v.into_iter().collect())
        .unwrap();
    assert_eq!(seen["DEVKIT_CONTRACT"], "1.0");
    assert_eq!(
        (seen["DEVKIT_RUN_ID"].as_str(), seen["DEVKIT_JSON"].as_str()),
        ("run-1", "1")
    );
    assert_eq!(
        (seen["DEVKIT_ROOT"].as_str(), seen["DEVKIT_MASK"].as_str()),
        ("/project", "TOKEN")
    );
}

#[test]
fn a_failing_report_plugin_exits_with_the_contract_code_and_the_error_object() {
    let e = go(&report(), Class::Report, true, &["fail"]);
    assert_eq!(
        (e.code, e.decoded.as_str()),
        (Exit::Refused.code(), "refused")
    );
    assert!(
        e.stdout.contains("\"ok\":false") && e.stdout.contains("do not ask it"),
        "{}",
        e.stdout
    );
    assert!(e.stderr.contains("the fixture refuses"), "{}", e.stderr);
    assert!(
        e.report.is_none(),
        "a failed run's object is the caller's to read from stdout"
    );
}

#[test]
fn a_plugin_that_prints_more_than_one_object_in_json_mode_breaks_the_contract() {
    let args = vec!["noisy".to_string()];
    let r = run(
        &report(),
        Class::Report,
        &env(true),
        &args,
        Path::new("."),
        HANG_LIMIT,
    );
    assert!(
        matches!(r, Err(paddock_tool::ToolError::BadOutput(_))),
        "{r:?}"
    );
    // Positive control: without JSON mode the same output is accepted as text.
    assert!(
        run(
            &report(),
            Class::Report,
            &env(false),
            &args,
            Path::new("."),
            HANG_LIMIT
        )
        .is_ok()
    );
}

#[test]
fn a_wrapper_passes_its_childs_exit_code_through_and_leaves_stdout_to_the_caller() {
    for code in [0, 1, 5, 77] {
        let e = go(&wrapper(), Class::Wrapper, false, &[&code.to_string()]);
        assert_eq!(e.code, code);
        assert!(
            e.stdout.is_empty() && e.report.is_none(),
            "a wrapper's output is not captured"
        );
    }
    assert!(
        go(&wrapper(), Class::Wrapper, false, &["77"])
            .decoded
            .contains("not a contract code")
    );
}

#[test]
fn a_plugin_that_cannot_be_started_is_a_spawn_error_naming_it() {
    let r = run(
        Path::new("/no/such/devkit-plugin"),
        Class::Report,
        &env(false),
        &[],
        Path::new("."),
        HANG_LIMIT,
    );
    match r {
        Err(paddock_tool::ToolError::Spawn(w)) => {
            assert!(w.contains("/no/such/devkit-plugin"), "{w}")
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_configured_plugin_of_another_major_is_refused_before_it_runs() {
    assert!(check("fixture", "1.0").is_ok());
    assert!(check("fixture", "2.0").is_err());
}
