//! The engine applies a check's declared `scope` and the contract's `skip` in one place (`run_checks`), and drops the findings a check
//! makes in its own source: a stand-in check that reports one finding in `a.txt` (and optionally one in its own source file) is run on
//! Paddock's root and on an app. Rust only.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::check::config::Config;
use paddock_dev::check::finding::Finding;
use paddock_dev::check::record::Precondition;
use paddock_dev::check::{Check, CheckOutput, CheckScope, Control, Ctx, RunOptions, run_checks};
use serde_json::json;
use std::path::Path;

/// A check that reports `a.txt:1`, and its own source file when `in_own_source`.
struct Probe {
    scope: CheckScope,
    in_own_source: bool,
    /// Whether the check asks the engine to leave its own source out.
    leaves_it_out: bool,
}

impl Check for Probe {
    fn id(&self) -> &'static str {
        "C997"
    }
    fn rule(&self) -> u32 {
        1
    }
    fn title(&self) -> &'static str {
        "stand-in"
    }
    fn scope(&self) -> CheckScope {
        self.scope
    }
    fn own_source_is_not_judged(&self) -> bool {
        self.leaves_it_out
    }
    fn control(&self) -> Control {
        Control {
            files: vec![("a.txt", "x\n")],
            expect: vec![("a.txt", 1)],
        }
    }
    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = vec![Finding::error("C997", 1, "a.txt", 1, "found", "fix")];
        // Not in the positive control's tree (made of memory): its expectation is the one finding in a.txt.
        if self.in_own_source && !ctx.is_in_memory() {
            findings.push(Finding::error("C997", 1, &self.own_source(), 3, "names what it reports", "none"));
        }
        CheckOutput {
            findings,
            probes: 1,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: "read".into(),
            },
        }
    }
}

fn options(root: &Path, config: Config) -> RunOptions {
    options_only(root, config, Some(vec!["C997".into()]))
}

fn options_only(root: &Path, config: Config, only: Option<Vec<String>>) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config,
        scope: None,
        only,
        files: None,
        today: "2026-12-12".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
    }
}

fn tree() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("a.txt"), "x\n").unwrap();
    d
}

fn run_with(scope: CheckScope, in_own_source: bool, leaves_it_out: bool, config: Config) -> serde_json::Value {
    let d = tree();
    let reg: Vec<Box<dyn Check>> = vec![Box::new(Probe {
        scope,
        in_own_source,
        leaves_it_out,
    })];
    run_checks(&options(d.path(), config), &reg).unwrap().json()
}

fn run(scope: CheckScope, in_own_source: bool, config: Config) -> serde_json::Value {
    run_with(scope, in_own_source, false, config)
}

fn found(report: &serde_json::Value) -> Vec<(String, u64)> {
    report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["file"].as_str().unwrap().to_string(), f["line"].as_u64().unwrap()))
        .collect()
}

#[test]
fn an_apps_check_never_runs_on_the_root_and_does_run_on_an_app() {
    // The positive control: the same check, run as an app, reports its finding, so the empty root answer is the engine's doing.
    let app = run(CheckScope::Apps, false, Config::bare("fixture"));
    assert_eq!(found(&app), vec![("a.txt".to_string(), 1)], "{app}");
    let root = run(CheckScope::Apps, false, Config::bare("paddock"));
    assert!(found(&root).is_empty(), "{root}");
    assert_eq!(root["errors"], 0, "{root}");
    let text = root["runs"].to_string();
    assert!(
        text.contains("not applicable: an apps check does not run on Paddock's own root"),
        "{text}"
    );
}

#[test]
fn root_and_both_scope_checks_run_on_the_root() {
    for scope in [CheckScope::Root, CheckScope::Both] {
        let root = run(scope, false, Config::bare("paddock"));
        assert_eq!(found(&root), vec![("a.txt".to_string(), 1)], "{scope:?}: {root}");
    }
}

/// The probe check run with `only` as the selection (`None`: the whole registry, as a run that names no check).
fn run_selected(only: Option<Vec<String>>, config: Config) -> serde_json::Value {
    let d = tree();
    let reg: Vec<Box<dyn Check>> = vec![Box::new(Probe {
        scope: CheckScope::Both,
        in_own_source: false,
        leaves_it_out: false,
    })];
    run_checks(&options_only(d.path(), config, only), &reg).unwrap().json()
}

#[test]
fn a_check_the_contract_skips_is_not_run_and_says_why() {
    let skipped = Config::bare("paddock").with("skip", json!({"C997": "an app-only check"}));
    let r = run_selected(None, skipped);
    assert!(found(&r).is_empty(), "{r}");
    assert!(
        r["runs"].to_string().contains("skipped here (conformance.skip): an app-only check"),
        "{r}"
    );
    // The same check without the entry runs.
    let r = run_selected(None, Config::bare("paddock"));
    assert_eq!(found(&r).len(), 1, "{r}");
    // A skip entry for another id leaves it alone.
    let other = Config::bare("paddock").with("skip", json!({"C996": "x"}));
    assert_eq!(found(&run_selected(None, other)).len(), 1);
}

#[test]
fn a_check_the_contract_skips_runs_when_only_names_it() {
    // `conformance.skip` shapes the default selection, as it shaped the JavaScript host's `conformance.only`: a run that names
    // the check runs it (the keychain action runs C99, which Paddock's conformance job skips, with `--only C99`).
    let skipped = || Config::bare("paddock").with("skip", json!({"C997": "runs as its own job"}));
    let named = run_selected(Some(vec!["C997".into()]), skipped());
    assert_eq!(found(&named), vec![("a.txt".to_string(), 1)], "{named}");
    // The positive control: the same contract, the check not named (a run of the whole registry), leaves it out with its reason.
    let unnamed = run_selected(None, skipped());
    assert!(found(&unnamed).is_empty(), "{unnamed}");
    assert!(
        unnamed["runs"]
            .to_string()
            .contains("skipped here (conformance.skip): runs as its own job"),
        "{unnamed}"
    );
}

#[test]
fn a_check_that_asks_has_its_own_source_left_out_and_counted_and_one_that_does_not_keeps_it() {
    let r = run_with(CheckScope::Both, true, true, Config::bare("fixture"));
    assert_eq!(found(&r), vec![("a.txt".to_string(), 1)], "{r}");
    let text = r["runs"].to_string();
    assert!(text.contains("tools/paddock-dev/src/check/c997.rs left out"), "{text}");
    // The positive control: without the ask, the finding in the own source stays (C183 reports its own register file on purpose).
    let r = run_with(CheckScope::Both, true, false, Config::bare("fixture"));
    assert_eq!(found(&r).len(), 2, "{r}");
}
