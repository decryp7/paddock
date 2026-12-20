#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use serde_json::json;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn test_of(app: &str, project: &str) -> BrowserTest {
    parse(app, "e2e/flows.spec.ts:743", project).unwrap()
}

const SELECT: &str = r#"npx playwright test "$PW_REPEAT_SPEC" --project="$PW_REPEAT_PROJECT""#;
const REPEAT: &str = r#" --repeat-each="$PW_REPEATS" --retries=0 --workers=1 --output="$PW_REPEAT_OUTPUT""#;

#[test]
fn the_commands_are_the_apps_own_end_to_end_commands_with_the_one_test_repeated() {
    let contract = json!({
        "ui": ["npm test"],
        "e2e": ["npm run build -w ui", "cd apps/x/app", "npx ng build", "P=$((1 + E2E_INDEX)) npx playwright test --project=chromium --shard=$E2E_SHARD"],
        "e2eWebkit": ["npm run build -w ui", "cd apps/x/app", "P=9 npx playwright test --project=webkit --workers=1", "echo later"],
    });
    assert_eq!(
        commands(&contract, &test_of("x", "webkit")).unwrap(),
        [
            "npm run build -w ui".to_string(),
            "cd apps/x/app".into(),
            format!("P=9 {SELECT} --list"),
            format!("P=9 {SELECT}{REPEAT}"),
        ]
    );
    let chromium = commands(&contract, &test_of("x", "chromium")).unwrap();
    assert_eq!(chromium[2], "npx ng build");
    assert_eq!(chromium[4], format!("P=$((1 + E2E_INDEX)) {SELECT}{REPEAT}"));
    // No phase runs Playwright: the builds every app's specs need, and the config's own port.
    assert_eq!(
        commands(&json!({"ui": ["npm test"]}), &test_of("x", "webkit")).unwrap(),
        [
            "npm run build -w ui".to_string(),
            "npm run build:e2e -w ui".into(),
            "cd apps/x/app".into(),
            format!("{SELECT} --list"),
            format!("{SELECT}{REPEAT}"),
        ]
    );
}

/// Every app with a Playwright config of its own, found from the tree: none needs a case in the code.
#[test]
fn every_app_with_a_playwright_config_gets_commands_that_run_in_its_folder() {
    let mut apps = Vec::new();
    for entry in std::fs::read_dir(repo().join("apps")).unwrap().flatten() {
        if !entry.path().join("app/playwright.config.ts").is_file() {
            continue;
        }
        let app = entry.file_name().into_string().unwrap();
        for project in ["chromium", "webkit"] {
            let t = test_of(&app, project);
            let lines = ci_run::expand(&commands(&contract::load(&repo(), &app).unwrap(), &t).unwrap()).unwrap();
            let Some(ci_run::Line::Cmd { text, cwd }) = lines.last() else {
                panic!("{app}: {lines:?}")
            };
            assert_eq!(cwd, &t.folder(), "{app} {project}");
            assert!(text.ends_with(REPEAT) && !text.contains("--shard"), "{app} {project}: {text}");
            // A config that takes no default port in CI names its variable in an error: the commands must set it.
            let config = std::fs::read_to_string(repo().join(t.folder()).join("playwright.config.ts")).unwrap();
            if let Some(var) = config.split("CI: set ").nth(1).and_then(|r| r.split_whitespace().next()) {
                assert!(text.contains(&format!("{var}=")), "{app} {project}: its config needs {var}: {text}");
            }
        }
        apps.push(app);
    }
    assert!(apps.len() >= 5, "{apps:?}");
}

fn args(app: &str, spec: &str, repeats: u32) -> BrowserRepeatArgs {
    BrowserRepeatArgs {
        app: app.into(),
        spec: spec.into(),
        project: "webkit".into(),
        repeats,
        output: "/job/results".into(),
        list: true,
        root: Some(repo()),
    }
}

#[test]
fn the_job_checks_every_input_again_and_hands_the_values_over_as_variables() {
    let (lines, env) = prepare(&args("dyno", "e2e/flows.spec.ts:1", 7), &repo()).unwrap();
    assert!(
        lines.iter().all(|l| !l.contains("flows.spec.ts")),
        "a value is in a command: {lines:?}"
    );
    let of = |k: &str| env.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone()).unwrap();
    assert!(of(SPEC_ENV).ends_with("apps/dyno/app/e2e/flows.spec.ts:1"), "{}", of(SPEC_ENV));
    assert_eq!((of(REPEATS_ENV), of(PROJECT_ENV)), ("7".into(), "webkit".into()));
    for (a, want) in [
        (args("dyno", "e2e/flows.spec.ts:1", 0), "out of range"),
        (args("dyno", "e2e/flows.spec.ts:1", MAX_REPEATS + 1), "out of range"),
        (args("dyno", "e2e/none.spec.ts:1", 1), "none.spec.ts is not on this checkout"),
        (args("pacenotes", "e2e/flows.spec.ts:1", 1), "no app with Playwright tests"),
        (args("../ui", "e2e/flows.spec.ts:1", 1), "--app"),
    ] {
        let mut out = Vec::new();
        assert_eq!(run(&a, &mut out), 1);
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.starts_with("::error::ci browser-repeat: ") && text.contains(want),
            "{want}: {text}"
        );
    }
}

/// The reporter the commands rely on reads the same variable, and every app's config gets it through `resultsReporters()`
/// (`tests/it/test_results_producers.rs` holds that each config spreads it).
#[test]
fn the_kit_switches_its_repeat_reporter_on_with_the_variable_the_commands_set() {
    let env_ts = std::fs::read_to_string(repo().join("ui/projects/paddock-e2e/src/env.ts")).unwrap();
    assert!(env_ts.contains(&format!("env['{REPEATS_ENV}']")) && env_ts.contains("kitFile('repeat-reporter')"));
    let reporter = std::fs::read_to_string(repo().join(REPORTER)).unwrap();
    assert!(reporter.contains(&format!("REPEATS_ENV = '{REPEATS_ENV}'")));
}
