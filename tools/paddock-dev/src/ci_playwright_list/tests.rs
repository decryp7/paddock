use super::*;

fn configs() -> Vec<String> {
    [
        "apps/debrief/app/playwright.config.ts",
        "apps/debrief/app/scripts/screenshots/playwright.config.ts",
        "apps/dyno/app/playwright.config.ts",
        "ui/playwright.config.ts",
        "ui/projects/paddock-e2e/selftest/playwright.config.ts",
    ]
    .map(String::from)
    .to_vec()
}

fn files(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn a_candidate_is_a_config_a_spec_an_e2e_file_or_the_shared_package() {
    for yes in [
        "ui/e2e/widgets.spec.ts",
        "apps/debrief/app/e2e/open.e2e.ts",
        "apps/dyno/app/e2e/helpers/page.ts",
        "apps/dyno/app/playwright.config.ts",
        "ui/projects/paddock-e2e/src/servers.ts",
    ] {
        assert!(is_candidate(yes), "{yes}");
    }
    for no in [
        "apps/dyno/app/src/app.ts",
        "ui/projects/paddock-ui/src/button.ts",
        "docs/rules.md",
        "crates/x/src/lib.rs",
    ] {
        assert!(!is_candidate(no), "{no}");
    }
}

#[test]
fn a_file_belongs_to_the_nearest_project_and_the_shared_package_to_all() {
    let c = configs();
    assert_eq!(owners(&c, "ui/e2e/widgets.spec.ts"), ["ui/playwright.config.ts"]);
    assert_eq!(owners(&c, "apps/dyno/app/e2e/a.spec.ts"), ["apps/dyno/app/playwright.config.ts"]);
    assert_eq!(
        owners(&c, "apps/debrief/app/scripts/screenshots/shot.spec.ts"),
        ["apps/debrief/app/scripts/screenshots/playwright.config.ts"],
        "the nearest enclosing project, not the app's main one"
    );
    assert_eq!(
        owners(&c, "ui/projects/paddock-e2e/selftest/a.spec.ts"),
        ["ui/projects/paddock-e2e/selftest/playwright.config.ts"]
    );
    assert_eq!(owners(&c, "ui/projects/paddock-e2e/src/servers.ts").len(), c.len());
}

#[test]
fn an_inactive_app_is_listed_and_not_run() {
    let (run, left) = plan(
        &configs(),
        &files(&["apps/dyno/app/e2e/a.spec.ts", "ui/e2e/b.spec.ts", "docs/rules.md"]),
        &["dyno".to_string()],
    );
    assert_eq!(run.into_iter().collect::<Vec<_>>(), ["ui/playwright.config.ts"]);
    assert_eq!(left.into_iter().collect::<Vec<_>>(), ["dyno"]);
    let (run, left) = plan(
        &configs(),
        &files(&["ui/projects/paddock-e2e/src/servers.ts"]),
        &["dyno".into(), "debrief".into()],
    );
    assert_eq!(run.len(), 2, "the shared package reaches the two foundation projects");
    assert_eq!(left.len(), 2);
}

/// What `playwright test --list --reporter=json` printed for a spec with `test.use({ trace })` inside a describe (run 9569's shape), the
/// machine's paths replaced by `/r`: the load error is in `errors` and no spec is listed, so every test of the run is lost.
const LOAD_ERROR: &str = r#"{"config":{},"suites":[],"errors":[{"message":"Cannot use({ trace }) in a describe group, because it forces a new worker.\nMake it top-level in the test file or put in the configuration file.","location":{"file":"/r/ui/e2e/bad.spec.ts","line":3,"column":8},"snippet":"..."}],"stats":{"expected":0,"unexpected":0}}"#;

#[test]
fn the_positive_control_a_worker_option_in_a_describe_is_a_finding() {
    let Verdict::Findings(lines) = judge(LOAD_ERROR, "") else {
        panic!("a load error is a finding")
    };
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0].starts_with("ui/e2e/bad.spec.ts:3: Cannot use({ trace }) in a describe group"),
        "{lines:?}"
    );
}

#[test]
fn listed_specs_are_counted_through_nested_suites() {
    let ok = r#"{"suites":[{"file":"a.spec.ts","specs":[],"suites":[{"specs":[{"file":"a.spec.ts","tests":[{},{}]},{"file":"a.spec.ts","tests":[{}]}]}]},{"file":"b.spec.ts","specs":[{"file":"b.spec.ts","tests":[{}]}]}],"errors":[]}"#;
    assert_eq!(judge(ok, ""), Verdict::Listed { tests: 4, files: 2 });
}

#[test]
fn zero_tests_listed_is_check_broken_and_never_a_pass() {
    assert!(matches!(judge(r#"{"suites":[],"errors":[]}"#, ""), Verdict::Broken(_)));
    assert!(matches!(judge("", ""), Verdict::Broken(_)), "no report and no error says nothing");
}

#[test]
fn a_config_that_does_not_load_is_a_finding_but_a_stale_ui_dist_is_not_measured() {
    assert!(matches!(judge("", "Error: boom\n    at x"), Verdict::Findings(_)));
    assert!(matches!(
        judge("", "Error: rebuild ui: npm run build -w ui"),
        Verdict::NotMeasured(_)
    ));
}

/// The command on a real Playwright, in a folder it makes itself: a spec that loads lists, a spec with the worker option in a describe is a
/// finding, and removing the bad spec makes it green again (ER-33). It starts no server and installs nothing; it needs the repository's
/// `node_modules` (a checkout without it skips the test and says so).
#[cfg(unix)]
#[test]
fn a_real_playwright_lists_a_good_spec_and_reports_the_bad_one() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let modules = root.join("node_modules");
    if !modules.join(".bin/playwright").is_file() {
        eprintln!(
            "skipped: {} has no node_modules/.bin/playwright (run ./dev deps install)",
            root.display()
        );
        return;
    }
    let dir = tempfile::tempdir().expect("a temporary folder");
    std::os::unix::fs::symlink(modules.canonicalize().expect("node_modules"), dir.path().join("node_modules")).expect("link");
    std::fs::write(
        dir.path().join(CONFIG_NAME),
        "import { defineConfig } from '@playwright/test';\nexport default defineConfig({ testDir: '.', testMatch: '*.spec.ts' });\n",
    )
    .expect("config");
    std::fs::write(
        dir.path().join("good.spec.ts"),
        "import { test } from '@playwright/test';\ntest('b', async () => {});\n",
    )
    .expect("good");
    let bad = dir.path().join("bad.spec.ts");
    std::fs::write(
        &bad,
        "import { test } from '@playwright/test';\ntest.describe('g', () => {\n  test.use({ trace: 'on' });\n  test('a', async () => {});\n});\n",
    )
    .expect("bad");
    let run = |dir: &Path| {
        let out = std::process::Command::new(modules.join(".bin/playwright"))
            .args(["test", "--list", "--reporter=json", "--config", CONFIG_NAME])
            .current_dir(dir)
            .output()
            .expect("playwright starts");
        judge(&String::from_utf8_lossy(&out.stdout), &String::from_utf8_lossy(&out.stderr))
    };
    let Verdict::Findings(lines) = run(dir.path()) else {
        panic!("the bad spec must be a finding")
    };
    assert!(
        lines[0].contains("bad.spec.ts:3: Cannot use({ trace }) in a describe group"),
        "{lines:?}"
    );
    std::fs::remove_file(bad).expect("remove");
    assert_eq!(run(dir.path()), Verdict::Listed { tests: 1, files: 1 });
}

/// The review date has not passed with the row still report-only and unrecorded (ER-41).
#[test]
fn a_row_past_its_review_date_is_blocking_or_recorded() {
    let today = jiff::Timestamp::now().to_zoned(jiff::tz::TimeZone::UTC).date().to_string();
    assert!(
        today.as_str() <= REVIEW_BY || BLOCKING || !BLOCKING_RECORD.is_empty(),
        "the playwright-list row is past its review date {REVIEW_BY}: make it blocking or delete it (ER-41)"
    );
}
