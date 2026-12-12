//! C33 (every window is checked with axe; keyboard flows and the accent are tested), ported from the JavaScript host (decision 371): the
//! Rust check against the JavaScript check's answers on fixture trees (the cases of the retired `c33-a11y-coverage.test.mjs`) and on
//! this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_runs, rust_answer, tree_of};

fn contracts(ids: &[&str]) -> String {
    let dialogs: serde_json::Map<String, serde_json::Value> = ids
        .iter()
        .map(|i| {
            (
                i.to_string(),
                serde_json::json!({"kind": "viewer", "modality": "modeless", "requiredChoice": false}),
            )
        })
        .collect();
    serde_json::json!({"version": 1, "base": [], "dialogs": dialogs}).to_string()
}
const AXE_ALL: &str = "import { axeEveryDialog } from '@decryp7/paddock-e2e';\ntest('dialogs', async ({ page }) => { expect(await axeEveryDialog(page, 'dialog-contracts.json')).toEqual({}); });\n";
const KEYS: &str =
    "import { expectTabOrder } from '@decryp7/paddock-e2e';\ntest('keys', async ({ page }) => { await expectTabOrder(page); });\n";
const ACCENT: &str = "import { accentProblems, cssRules } from '@decryp7/paddock-ui/shell';\nit('accent', () => expect(accentProblems(cssRules(css), 'demo')).toEqual([]));\n";
const AXE_ONE: &str = "import { axeViolations } from '@decryp7/paddock-e2e';\ntest('a', async ({ page }) => { await page.goto('/#/dialog?id=pd.about'); expect(await axeViolations(page)).toEqual([]); });\n";

fn module(ids: &[&str]) -> String {
    let body: String = ids.iter().map(|id| format!("  '{id}': {{\n    id: '{id}',\n  }},\n")).collect();
    format!("export const DIALOG_CONTRACTS = {{\n{body}}} as const;\n")
}

#[test]
fn c33_good_axe_over_every_dialog_a_keyboard_flow_and_an_accent_test() {
    let spec = format!("{AXE_ALL}{KEYS}");
    let c = contracts(&["pd.about", "db.rename"]);
    let d = tree_of(&[
        ("app/e2e/a11y.spec.ts", &spec),
        ("app/src/theme.spec.ts", ACCENT),
        ("app/src-tauri/dialog-contracts.json", &c),
    ]);
    hold("c33-good", "C33", d.path());
}

#[test]
fn c33_bad_no_spec_runs_axe_at_all() {
    let d = tree_of(&[(
        "app/e2e/home.spec.ts",
        "test('home', async ({ page }) => { await page.goto('/'); });\n",
    )]);
    hold("c33-no-axe", "C33", d.path());
}

#[test]
fn c33_bad_a_dialog_nobody_checks_is_named_and_naming_it_in_a_spec_that_runs_axe_covers_it() {
    let home = format!(
        "import {{ axeViolations }} from '@decryp7/paddock-e2e';\ntest('home', async ({{ page }}) => {{ expect(await axeViolations(page)).toEqual([]); }});\n{KEYS}"
    );
    let c = contracts(&["pd.about", "db.rename"]);
    let files = vec![
        ("app/e2e/home.spec.ts", home.as_str()),
        ("app/src/theme.spec.ts", ACCENT),
        ("app/src-tauri/dialog-contracts.json", c.as_str()),
    ];
    hold("c33-uncovered", "C33", tree_of(&files).path());
    let mut covered = files.clone();
    covered.push((
        "app/e2e/dialogs.spec.ts",
        "import { axeViolations } from '@decryp7/paddock-e2e';\n// 'pd.about' 'db.rename'\ntest('d', async () => { await axeViolations(page); });\n",
    ));
    hold("c33-covered", "C33", tree_of(&covered).path());
}

#[test]
fn c33_a_skipped_dialog_needs_a_reason_and_must_still_exist() {
    let spec = format!("import {{ axeViolations }} from '@decryp7/paddock-e2e';\nawait axeViolations(page);\n{KEYS}");
    let c = contracts(&["db.reset"]);
    let ok = r#"{"a11y":{"skip":{"db.reset":"opens only after a reset"}}}"#;
    let base = [
        ("app/e2e/a11y.spec.ts", spec.as_str()),
        ("app/src/theme.spec.ts", ACCENT),
        ("app/src-tauri/dialog-contracts.json", c.as_str()),
    ];
    let mut good = base.to_vec();
    good.push(("paddock.conformance.json", ok));
    hold("c33-skip-ok", "C33", tree_of(&good).path());
    let mut bad = base.to_vec();
    bad.push(("paddock.conformance.json", r#"{"a11y":{"skip":{"db.reset":" ","db.gone":"old"}}}"#));
    hold("c33-skip-bad", "C33", tree_of(&bad).path());
}

/// The two hosts word a JSON parse error differently (V8 and serde_json), so this case is held to the shape, not recorded.
#[test]
fn c33_a_broken_contract_file_is_an_error() {
    let spec = format!("import {{ axeViolations }} from '@decryp7/paddock-e2e';\nawait axeViolations(page);\n{KEYS}");
    let d = tree_of(&[
        ("app/e2e/a11y.spec.ts", &spec),
        ("app/src/theme.spec.ts", ACCENT),
        ("app/src-tauri/dialog-contracts.json", "{ nope"),
    ]);
    let got = rust_answer("C33", d.path(), "fixture");
    let f = got["findings"].as_array().unwrap();
    assert_eq!(f.len(), 1, "{got}");
    assert_eq!(f[0]["severity"], "error");
    assert!(
        f[0]["message"]
            .as_str()
            .unwrap()
            .starts_with("app/src-tauri/dialog-contracts.json is not readable ("),
        "{got}"
    );
}

#[test]
fn c33_warns_not_fails_when_there_is_no_keyboard_flow_or_accent_test() {
    let c = contracts(&["pd.about"]);
    hold(
        "c33-warnings",
        "C33",
        tree_of(&[("app/e2e/a11y.spec.ts", AXE_ALL), ("app/src-tauri/dialog-contracts.json", &c)]).path(),
    );
}

#[test]
fn c33_reads_the_generated_dialog_contracts_ts_of_a_dialogs_table() {
    let m = module(&["pd.about", "db.rename"]);
    hold(
        "c33-module",
        "C33",
        tree_of(&[("app/e2e/a11y.spec.ts", AXE_ONE), ("app/src/app/generated/dialog-contracts.ts", &m)]).path(),
    );
    hold(
        "c33-module-broken",
        "C33",
        tree_of(&[
            ("app/e2e/a11y.spec.ts", AXE_ONE),
            ("app/src/app/generated/dialog-contracts.ts", "export const X = 1;"),
        ])
        .path(),
    );
}

/// C33 runs on the apps only (scope `apps`) and the Paddock contract does not run it yet, so each app of this tree is run as its own
/// tree, findings allowed.
#[test]
fn live_c33_each_app_runs_and_answers_as_the_javascript_did() {
    let apps = std::fs::read_dir(crate::check::repo_root().join("apps")).unwrap();
    let mut names: Vec<String> = apps.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert!(!names.is_empty());
    for app in names {
        live_tree_runs("C33", &format!("apps/{app}"), &app);
    }
}

/// ER-33: a spec the check lists but cannot read. The JavaScript check read it as empty (here: no spec runs axe any more, an error);
/// the port reports "not measured".
#[cfg(unix)]
#[test]
fn c33_an_unreadable_spec_is_not_measured_where_the_javascript_read_it_as_empty() {
    let spec = format!("{AXE_ALL}{KEYS}");
    crate::ported::blind(
        "c33-blind-spec",
        "C33",
        &[("app/e2e/a11y.spec.ts", &spec), ("app/src/theme.spec.ts", ACCENT)],
        "app/e2e/a11y.spec.ts",
        "JS: ctx.read is null, read as '', so no spec runs axe: an error",
    );
}
