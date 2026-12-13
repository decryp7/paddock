//! C85 (features.toml register, report-only): its pure parts (the test lookup, the owed bounds, the Rust test-item blanking, the
//! summary, git blame's dates) and its answers against the recorded JavaScript ones (`ported::hold_set`), plus the inputs that reach
//! git (stand-ins) and the CLI's `--version` and job summary.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::ported::{hold_set, tree_of};
use paddock_dev::check::c85::{
    C85With, Inputs, UntilKind, blame_dates, owed_summary, parse_date, rust_production, test_exists, until_state, vm_step_ids,
};
use paddock_dev::check::util::mini_toml;
use paddock_dev::check::{Check, RunOptions, run_checks};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

const NAV: &str = "export const NAV = [\n  { id: 'models', label: 'Models' },\n  { id: 'chat', label: 'Chat' },\n];\n";
const CONTRIB: &str =
    "const a = DIALOG_CONTRACTS['pw.quit'];\ndefineSettingsPage({\n    id: 'pw.general',\n  });\ndefineSettingsPage({ id: 'pw.chats' });\n";
const RS: &str = "fn spec(kind: &'static str) {}\nfn a() { let s = spec(\"load-model\", \"t\"); let o = os_prompt_spec(\n  \"install-service\",\n  \"x\"); }\n#[cfg(test)]\nmod t { fn x() { spec(\"only-in-tests\"); } }\nfn later() { let j = JobSpec { kind: \"after-tests\", ..d() }; }\n#[cfg(test)]\nfn helper() { spec(\"second-test-item\"); }\n";
const CMDS: &str = "export const APP_COMMANDS = {\n  overview: { kind: 'query', windows: [] },\n  start_load_model: { kind: 'mutation', windows: [] },\n};\n";
const SPEC: &str = "test('loads a model and reads it back', () => {});\n";
const CONTRACTS: &str = "export const DIALOG_CONTRACTS = {\n  'pw.quit': {\n    id: 'pw.quit',\n    kind: 'decision',\n  },\n};\n";
const GOOD: &str = r#"[[feature]]
id = "models.load"
title = "Load a model"
surfaces = ["route:/models", "route:/chat", "dialog:pw.quit", "settings:pw.general", "settings:pw.chats", "job:load-model", "job:install-service", "job:after-tests"]
wires = ["app-command:overview", "app-command:start_load_model"]
platforms = ["macos", "windows", "linux"]
tests = { tauri = "app/e2e-tauri/models.e2e.ts#loads a model and reads it back", outcome = "app/e2e-tauri/models.e2e.ts#loads a model", layout = "app/e2e-tauri/models.e2e.ts#loads a model" }
"#;

fn app_files() -> Vec<(&'static str, String)> {
    vec![
        ("app/src/app/shell/nav.ts", NAV.into()),
        ("app/src/app/shell/contributions.ts", CONTRIB.into()),
        ("app/src-tauri/src/app_commands.rs", RS.into()),
        ("app/src/app/generated/app-commands.ts", CMDS.into()),
        ("app/src/app/generated/dialog-contracts.ts", CONTRACTS.into()),
        ("app/e2e-tauri/models.e2e.ts", SPEC.into()),
    ]
}

/// An app tree: the files above, `features` as features.toml (none when `None`), and `extra` over them (a `None` text drops a file).
fn app(features: Option<&str>, extra: &[(&'static str, Option<&str>)]) -> tempfile::TempDir {
    let mut files: BTreeMap<&str, String> = app_files().into_iter().collect();
    if let Some(f) = features {
        files.insert("features.toml", f.to_string());
    }
    for (path, text) in extra {
        match text {
            Some(t) => files.insert(path, t.to_string()),
            None => files.remove(path),
        };
    }
    let list: Vec<(&str, &str)> = files.iter().map(|(p, t)| (*p, t.as_str())).collect();
    tree_of(&list)
}

fn owed_row(until: &str) -> String {
    format!("{GOOD}owed = [\"layout\"]\nowed_why = \"w\"\nowed_until = \"{until}\"\n")
        .replace(", layout = \"app/e2e-tauri/models.e2e.ts#loads a model\" }", " }")
}

fn day(s: &str) -> jiff::civil::Date {
    parse_date(s).unwrap()
}

fn tags(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn c85_until_state_bounds_tags_and_dates() {
    let t = tags(&["demo-v1.0.0", "demo-v1.0.2", "demo-v1.0.3"]);
    let now = day("2026-11-12");
    let kind = |u: &str, since: Option<&str>| {
        let since =
            since.map(|s| jiff::Timestamp::from_second(day(s).to_zoned(jiff::tz::TimeZone::UTC).unwrap().timestamp().as_second()).unwrap());
        until_state(Some(&json!(u)), "demo", now, Some(&t), since).err().map(|e| e.0)
    };
    assert_eq!(kind("demo-v1.1.0", None), None);
    assert_eq!(kind("demo-v1.0.4", None), None);
    assert_eq!(kind("demo-v1.0.3", None), Some(UntilKind::Reached));
    assert_eq!(kind("demo-v1.0.1", None), Some(UntilKind::Reached));
    assert_eq!(kind("demo-v1.2.0", None), Some(UntilKind::TooFar));
    assert_eq!(kind("pitwall-v1.1.0", None), Some(UntilKind::Bad));
    assert_eq!(kind("2026-12-01", None), None);
    assert_eq!(kind("2026-11-12", None), Some(UntilKind::Reached));
    assert_eq!(kind("2026-11-11", None), Some(UntilKind::Reached));
    assert_eq!(kind("2026-02-30", None), Some(UntilKind::Bad));
    assert_eq!(kind("2027-01-12", None), Some(UntilKind::TooFar));
    assert_eq!(kind("2026-11-15", Some("2026-09-20")), None);
    let why = until_state(
        Some(&json!("2026-12-31")),
        "demo",
        now,
        Some(&t),
        Some(jiff::Timestamp::from_second(1_790_000_000).unwrap()),
    )
    .unwrap_err()
    .1;
    assert!(why.contains("more than 60 days after the entry was written (2026-09-21)"), "{why}");
    assert_eq!(
        until_state(Some(&json!("demo-v1.1.0")), "demo", now, Some(&[]), None)
            .unwrap_err()
            .0,
        UntilKind::NotMeasured
    );
    assert_eq!(until_state(None, "demo", now, None, None).unwrap_err().0, UntilKind::Bad);
}

#[test]
fn c85_a_test_is_a_live_call_or_a_test_fn() {
    let files: BTreeMap<&str, &str> = [
        ("a.e2e.ts", "/* test('in a comment', */\n// test('line comment')\nfoo.test('after a dot');\n'test(\"in a string\")';\ntest.skip('skipped one');\nit.only('only one', () => {});\ntest(\"quote \\\"x\\\" in title\");\n  test('real one', () => {});\n"),
        ("t.rs", "#[test]\n#[ignore]\nfn a_test() {}\nfn helper() {}\n#[tokio::test]\nasync fn an_async_test() {}\n"),
        ("x.py", "def test_x(): pass\n"),
    ]
    .into_iter()
    .collect();
    let read = |p: &str| files.get(p).map(|s| s.to_string());
    let ok = |spec: &str| test_exists(spec, &read);
    assert!(ok("a.e2e.ts#real one").is_ok());
    assert!(ok("a.e2e.ts#real").is_ok(), "a title is the start of the call's first argument");
    assert!(ok("a.e2e.ts#only one").is_ok());
    assert!(ok("a.e2e.ts#quote \"x\" in title").is_ok());
    for (spec, why) in [
        ("a.e2e.ts#in a comment", "has no test titled"),
        ("a.e2e.ts#line comment", "has no test titled"),
        ("a.e2e.ts#after a dot", "has no test titled"),
        ("a.e2e.ts#in a string", "has no test titled"),
        ("a.e2e.ts#skipped one", "skipped (.skip or .fixme)"),
        ("t.rs#helper", "has no test titled"),
        ("t.rs#not a name", "a Rust test is named by its fn name"),
        ("x.py#test_x", "not a file type C85 can read"),
        ("gone.ts#x", "gone.ts does not exist"),
        ("a.e2e.ts", "it must be written path#title"),
    ] {
        let got = ok(spec).unwrap_err();
        assert!(got.contains(why), "{spec}: {got}");
    }
    assert!(ok("t.rs#a_test").is_ok() && ok("t.rs#an_async_test").is_ok());
}

#[test]
fn c85_rust_production_blanks_test_items_and_keeps_lines() {
    let out = rust_production(RS);
    assert_eq!(out.lines().count(), RS.lines().count());
    assert!(!out.contains("only-in-tests") && !out.contains("second-test-item"), "{out}");
    assert!(out.contains("load-model") && out.contains("after-tests"), "{out}");
    let attrs = "#[cfg(test)]\n#[allow(dead_code)]\nuse x::y;\nfn keep() {}\n";
    assert_eq!(rust_production(attrs).lines().nth(3), Some("fn keep() {}"));
}

#[test]
fn c85_owed_summary_and_vm_steps_and_blame() {
    let text = format!(
        "{}\n[[feature]]\nid = \"b\"\nowed = [\"tauri\", \"vm:linux\"]\nowed_until = \"2026-12-01\"\n",
        owed_row("demo-v1.1.0")
    );
    let parsed = mini_toml::parse(&text, &mut 0);
    assert_eq!(
        owed_summary(parsed.rows("feature"), "demo"),
        "C85 demo: owed 3 tests on 2 features; nearest expiry: 2026-12-01, demo-v1.1.0; not measured: panes, tray popovers, widget kinds"
    );
    let ids = vm_step_ids("row('helper-smart', 1)\n  row( 'win:x' )\nnotrow('y')\n");
    assert!(ids.contains("helper-smart") && ids.contains("win:x") && !ids.contains("y"));
    let sha = "a".repeat(40);
    let porcelain = format!(
        "{sha} 1 1 2\nauthor A\ncommitter-time 1790000000\n\tline one\n{sha} 2 2\n\tline two\n{} 3 3 1\nauthor Not Committed Yet\ncommitter-time 1800000000\n\tline three\n",
        "0".repeat(40)
    );
    let dates = blame_dates(&porcelain);
    assert_eq!(dates.keys().copied().collect::<Vec<_>>(), vec![1, 2]);
    assert_eq!(dates[&2].as_second(), 1_790_000_000);
}

/// C85 over `root` as app "demo" with stand-in git: `tags` for the tag list, `blame` for the dates, and the run's options.
fn run_with(root: &Path, tag_list: Option<Vec<String>>, blame: BTreeMap<usize, jiff::Timestamp>, config: &[(&str, Value)]) -> Value {
    let mut cfg = paddock_dev::check::config::Config::bare("demo").with("appDir", json!("app"));
    for (k, v) in config {
        cfg = cfg.with(k, v.clone());
    }
    let opts = RunOptions {
        root: root.to_path_buf(),
        config: cfg,
        scope: None,
        only: None,
        files: None,
        today: "2026-11-12".into(),
        base_ref: None,
        ci: Some(false),
    };
    let check = C85With(Inputs {
        tags: Box::new(move |_, _| tag_list.clone()),
        blame: Box::new(move |_| blame.clone()),
    });
    let reg: Vec<Box<dyn Check>> = vec![Box::new(check)];
    run_checks(&opts, &reg).unwrap().json()
}

fn messages(report: &Value) -> Vec<String> {
    report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["message"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn c85_reads_tags_from_git_only_with_a_paddock_checkout_and_dates_from_blame() {
    let d = app(Some(&owed_row("demo-v1.0.3")), &[]);
    let paddock = d.path().to_string_lossy().to_string();
    // Without a checkout no tag is read: the owed tag cannot be checked, which is not measured, never a pass.
    let r = run_with(d.path(), Some(tags(&["demo-v1.0.3"])), BTreeMap::new(), &[]);
    assert!(messages(&r).iter().any(|m| m.contains("no demo-v* tag is known")), "{r}");
    // With one, git's tags are used: the owed tag exists, so it was due.
    let r = run_with(
        d.path(),
        Some(tags(&["demo-v1.0.3"])),
        BTreeMap::new(),
        &[("paddock", json!(paddock))],
    );
    assert!(
        messages(&r).iter().any(|m| m.contains("is not past the latest tag demo-v1.0.3")),
        "{r}"
    );
    // A release run says so, and the finding stays a warning.
    let r = run_with(
        d.path(),
        Some(tags(&["demo-v1.0.3"])),
        BTreeMap::new(),
        &[("paddock", json!(paddock)), ("version", json!("demo-v1.1.0"))],
    );
    assert!(
        messages(&r)
            .iter()
            .any(|m| m.ends_with("(reported at the release; it does not block the tag)")),
        "{r}"
    );
    assert_eq!(r["errors"], 0, "{r}");
    // The date bound counts from the commit that wrote the line (owed_until is line 10).
    let d = app(Some(&owed_row("2026-12-31")), &[]);
    let old = jiff::Timestamp::from_second(1_790_000_000).unwrap();
    let r = run_with(d.path(), None, [(10, old)].into_iter().collect(), &[]);
    assert!(
        messages(&r)
            .iter()
            .any(|m| m.contains("more than 60 days after the entry was written (2026-09-21)")),
        "{r}"
    );
    let r = run_with(d.path(), None, BTreeMap::new(), &[]);
    assert!(messages(&r).is_empty(), "{r}");
}

#[test]
fn c85_appends_the_owed_summary_to_the_job_summary_the_cli_names() {
    let d = app(Some(&owed_row("demo-v1.1.0")), &[]);
    let summary = d.path().join("summary.md");
    run_with(
        d.path(),
        None,
        BTreeMap::new(),
        &[("stepSummary", json!(summary.to_string_lossy()))],
    );
    let text = std::fs::read_to_string(&summary).unwrap();
    assert!(
        text.starts_with("C85 demo: owed 1 tests on 1 features; nearest expiry: demo-v1.1.0;"),
        "{text}"
    );
    // Without the file named, nothing is written anywhere.
    let d = app(Some(&owed_row("demo-v1.1.0")), &[]);
    run_with(d.path(), None, BTreeMap::new(), &[]);
    assert!(!d.path().join("summary.md").exists());
}

#[test]
fn c85_the_cli_passes_version_and_the_step_summary() {
    let d = app(
        Some(&owed_row("demo-v1.0.3")),
        &[("paddock.ci.json", Some(r#"{"app":"demo","appDir":"app"}"#))],
    );
    let summary = d.path().join("s.md");
    let argv: Vec<String> = [
        "--app",
        "demo",
        "--root",
        &d.path().to_string_lossy(),
        "--only",
        "C85",
        "--json",
        "--version",
        "demo-v1.1.0",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let summary_text = summary.to_string_lossy().to_string();
    let env = move |n: &str| (n == "GITHUB_STEP_SUMMARY").then(|| summary_text.clone());
    paddock_dev::check::conformance::run(&argv, &mut out, &mut err, &env);
    let text = std::fs::read_to_string(&summary).unwrap_or_default();
    assert!(
        text.contains("C85 demo: owed 1 tests on 1 features"),
        "{text}\n{}",
        String::from_utf8_lossy(&err)
    );
}

// ---- parity with the recorded JavaScript answers ----------------------------------------------------------------------------

fn parity(case: &str, features: Option<&str>, extra: &[(&'static str, Option<&str>)], js: Value, rust: &[(&str, Value)]) {
    let d = app(features, extra);
    hold_set(case, "C85", d.path(), &js, rust, None);
}

#[test]
fn c85_a_complete_register_passes() {
    parity("c85-complete", Some(GOOD), &[], json!({}), &[]);
}

#[test]
fn c85_a_missing_register_is_one_warning() {
    parity("c85-no-register", None, &[], json!({}), &[]);
}

#[test]
fn c85_gaps_in_the_register_are_found() {
    let text = r#"[[feature]]
id = "models.load"
title = "Load a model"
surfaces = ["route:/models", "dialog:pw.quit", "settings:pw.general", "job:load-model", "job:gone", "screen:x", "route:/old"]
wires = ["app-command:overview", "wire-typo", "app-command:retired"]
platforms = ["macos", "linux", "beos"]
tests = { tauri = "app/e2e-tauri/models.e2e.ts#no such test", outcome = 3, vm = ["macos:step-a", "bad step"] }
na = ["layout", "tauri", "other"]
supporting = ["app/e2e-tauri/models.e2e.ts#loads a model", "app/missing.ts#x"]

[[feature]]
id = "Bad Id"
surfaces = []
platforms = ["macos", "windows", "linux"]
wires = ["privileged:helper"]
owed = ["tauri", "outcome", "layout", "vm:macos", "nonsense"]
owed_until = "2020-01-01"

[[feature]]
id = "models.load"
title = "dup"
surfaces = ["route:/chat"]
wires = "x"
tests = "x"

[[unlisted]]
surface = "settings:pw.chats"
why = "deliberate"

[[unlisted]]
surface = "job:after-tests"

broken line here
key = [1,
"#;
    let wiring = "[[unwired]]\nwire = \"app-command\"\nkind = \"start_load_model\"\n[caps]\nunlisted = 1\n";
    parity("c85-gaps", Some(text), &[("wiring.toml", Some(wiring))], json!({}), &[]);
}

#[test]
fn c85_sources_it_cannot_read_are_not_measured_and_an_empty_reader_is_broken() {
    parity(
        "c85-sources",
        Some(GOOD),
        &[
            ("app/src/app/shell/nav.ts", None),
            ("app/src/app/generated/app-commands.ts", Some("export const X = 1;\n")),
        ],
        json!({}),
        &[],
    );
}

#[test]
fn c85_the_dialog_tables_agree_both_ways() {
    let contrib = "const a = DIALOG_CONTRACTS['pw.quit'];\nconst b = DIALOG_CONTRACTS['pw.extra'];\ndefineSettingsPage({ id: 'pw.general' });\ndefineSettingsPage({ id: 'pw.chats' });\n";
    let contracts = "export const DIALOG_CONTRACTS = {\n  'pw.quit': {\n  },\n  'pw.only-rust': {\n  },\n};\n";
    parity(
        "c85-dialogs",
        Some(GOOD),
        &[
            ("app/src/app/shell/contributions.ts", Some(contrib)),
            ("app/src/app/generated/dialog-contracts.ts", Some(contracts)),
        ],
        json!({}),
        &[],
    );
}

#[test]
fn c85_owed_tags_are_bounded_by_the_known_tags() {
    let t = json!(["fixture-v1.0.0", "fixture-v1.0.3"]);
    let opts = |extra: &[(&'static str, Value)]| -> (Value, Vec<(&'static str, Value)>) {
        let mut js = json!({"paddock": "/nonexistent", "tags": t});
        let mut rust = vec![("paddock", json!("/nonexistent")), ("tags", t.clone())];
        for (k, v) in extra {
            js[*k] = v.clone();
            rust.push((*k, v.clone()));
        }
        (js, rust)
    };
    for (case, until, extra) in [
        ("c85-owed-open", "fixture-v1.1.0", vec![]),
        ("c85-owed-reached", "fixture-v1.0.3", vec![]),
        ("c85-owed-too-far", "fixture-v1.2.0", vec![]),
        ("c85-owed-release", "fixture-v1.0.3", vec![("version", json!("fixture-v1.1.0"))]),
        ("c85-owed-passed-date", "2020-01-01", vec![]),
    ] {
        let (js, rust) = opts(&extra);
        parity(case, Some(&owed_row(until)), &[], js, &rust);
    }
    // No tag known: not measured, never a pass.
    parity("c85-owed-no-tags", Some(&owed_row("fixture-v1.1.0")), &[], json!({}), &[]);
}

#[test]
fn c85_vm_steps_need_the_manifest() {
    let row = GOOD
        .replace("platforms = [\"macos\", \"windows\", \"linux\"]", "platforms = [\"windows\"]")
        .replace(
            "layout = \"app/e2e-tauri/models.e2e.ts#loads a model\" }",
            "layout = \"app/e2e-tauri/models.e2e.ts#loads a model\", vm = [\"windows:helper-smart\"] }",
        );
    parity("c85-vm-unread", Some(&row), &[], json!({}), &[]);
}

#[test]
fn c85_live_tree_runs() {
    crate::ported::live_tree_runs("C85", "apps/pitwall", "pitwall");
}

/// Pitwall's release runs C85 through `./dev conformance` and lets its exit code through: a source it cannot read (not measured), a
/// broken reader and a usage error fail the plan; only the owed findings are report-only, as C85's own warnings (ADR 0089).
#[test]
fn c85_pitwall_release_runs_it_without_swallowing_its_exit_code() {
    use yaml_rust2::{Yaml, YamlLoader};
    let root = crate::check::repo_root();
    let text = std::fs::read_to_string(root.join(".gitea/workflows/pitwall-release.yml")).unwrap();
    let doc = &YamlLoader::load_from_str(&text).unwrap()[0];
    let Yaml::Hash(jobs) = &doc["jobs"] else { panic!("no jobs") };
    let runs: Vec<(String, bool)> = jobs
        .values()
        .filter_map(|j| j["steps"].as_vec())
        .flatten()
        .filter_map(|s| s["run"].as_str().map(|r| (r.to_string(), !s["continue-on-error"].is_badvalue())))
        .filter(|(r, _)| r.contains("--only C85"))
        .collect();
    assert_eq!(runs.len(), 1, "one C85 step: {runs:?}");
    let (run, continues) = &runs[0];
    assert!(run.starts_with("./dev conformance ") && run.contains("--version"), "{run}");
    assert!(!continues, "a failure of C85 fails the plan");
    for swallow in ["||", "; true", "| true"] {
        assert!(!run.contains(swallow), "{run}");
    }
    assert!(
        !text.contains("::warning::C85"),
        "the owed findings are C85's own warnings, not a shell fallback"
    );
}

/// A release run on a source it cannot read is not a pass: the CLI exits non-zero although every owed finding is a warning.
#[test]
fn c85_a_release_run_on_a_source_it_cannot_read_fails() {
    let d = app(
        Some(&owed_row("demo-v1.0.3")),
        &[
            ("paddock.ci.json", Some(r#"{"app":"demo","appDir":"app"}"#)),
            ("app/src/app/shell/nav.ts", None),
        ],
    );
    let root = d.path().to_string_lossy().to_string();
    let argv: Vec<String> = ["--app", "demo", "--root", &root, "--only", "C85", "--version", "demo-v1.1.0"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = paddock_dev::check::conformance::run(&argv, &mut out, &mut err, &|_| None);
    assert_ne!(code, 0, "{}", String::from_utf8_lossy(&out));
}
