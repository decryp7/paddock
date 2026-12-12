//! C33: accessibility is checked for every window (plan X49, WCAG 2.2 AA). Static, from the app's tests:
//! - some e2e spec runs axe (`axeViolations`, `axeInThemes`, `axeTargets`, `axeEveryDialog` of @decryp7/paddock-e2e);
//! - every dialog of the app's contracts is covered (the generated `dialog-contracts.ts` of its `dialogs!` table, ADR 0026; or a legacy
//!   `dialog-contracts.json` until the app moves): either one spec calls `axeEveryDialog(` (all dialogs, both themes) or each dialog id
//!   is named in a spec that runs axe; a dialog that cannot open alone is listed in "a11y.skip" with why;
//! - warnings: no keyboard-only flow (`expectTabOrder`, `expectReachableByKeyboard`, `expectEscapeReturnsFocus`, `tabWalk`), and no unit
//!   test runs `accentProblems` on the app's accent.
//!
//! `"a11y": { "contracts": "app/src/app/generated/dialog-contracts.ts", "skip": { "db.confirm-reset": "opens only after a reset" } }`.
//! A spec or contracts file that exists but cannot be read is not measured (ER-33).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C33-a11y-coverage.mjs`, retired with decision 371): its answers are recorded
//! in `tests/fixtures/check/recorded/c33-*.json` and `tests/it/check_c33.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::{is_js_space, rx};
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Needs};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

static SPEC_NAME: LazyLock<Regex> = LazyLock::new(|| rx(r"\.(?:spec|test)\.[mc]?[jt]sx?$"));
static E2E_FILE: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)e2e/.*\.[mc]?[jt]sx?$"));
static AXE: LazyLock<Regex> = LazyLock::new(|| rx(r"\b(?:axeViolations|axeInThemes|axeTargets|axeEveryDialog|AxeBuilder)\b"));
static KEYBOARD: LazyLock<Regex> =
    LazyLock::new(|| rx(r"\b(?:expectTabOrder|expectReachableByKeyboard|unreachableByKeyboard|expectEscapeReturnsFocus|tabWalk)\b"));
static EVERY_DIALOG: LazyLock<Regex> = LazyLock::new(|| rx(r"\baxeEveryDialog\s*\("));
static ACCENT: LazyLock<Regex> = LazyLock::new(|| rx(r"\baccentProblems\s*\("));
/// JavaScript's `/^  '([a-z0-9.-]+)': \{$/gm`, whose `$` also holds before a `\r`.
static MODULE_ID: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^  '([a-z0-9.-]+)': \{\r?$"));

fn is_spec(f: &str) -> bool {
    SPEC_NAME.is_match(f) || E2E_FILE.is_match(f)
}

/// The dialog ids of a generated `dialog-contracts.ts` (`paddock_dialogs::ts::contracts_module` writes one per line).
pub fn ids_of_module(text: &str) -> Result<Vec<String>, String> {
    if !text.contains("export const DIALOG_CONTRACTS = {") {
        return Err("it is not a generated dialog-contracts.ts".to_string());
    }
    Ok(MODULE_ID.captures_iter(text).map(|c| c[1].to_string()).collect())
}

/// The dialog ids of a legacy `dialog-contracts.json`: the keys of its `dialogs`.
fn ids_of_json(text: &str) -> Result<Vec<String>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    Ok(v.get("dialogs")
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default())
}

/// The check.
pub struct C33;

impl Check for C33 {
    fn id(&self) -> &'static str {
        "C33"
    }

    fn rule(&self) -> u32 {
        40
    }

    fn title(&self) -> &'static str {
        "Every window is checked with axe; keyboard flows and the accent are tested"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Apps
    }

    fn needs(&self) -> Needs {
        Needs::Ui
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "app/e2e/a11y.spec.ts",
                    "await axeViolations(page);\n// 'pd.about'\nawait expectTabOrder(page);\n",
                ),
                ("app/src/theme.spec.ts", "expect(accentProblems(rules, 'demo')).toEqual([]);\n"),
                (
                    "app/src/app/generated/dialog-contracts.ts",
                    "export const DIALOG_CONTRACTS = {\n  'pd.about': {\n  },\n  'db.rename': {\n  },\n} as const;\n",
                ),
            ],
            expect: vec![("app/src/app/generated/dialog-contracts.ts", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let config = ctx.config();
        let app_dir_name = config.str("appDir").to_string();
        let app_dir = format!("{app_dir_name}/");
        let files = ctx.files();
        let mut unread = Vec::new();
        let mut texts: Vec<(String, String)> = Vec::new();
        for f in files
            .iter()
            .filter(|f| f.starts_with(&app_dir) && is_spec(f) && !f.contains("node_modules/"))
        {
            match ctx.read(f) {
                Some(t) => texts.push((f.clone(), t.to_string())),
                None => unread.push(f.clone()),
            }
        }
        let probes = texts.len() + unread.len();
        let done = |findings: Vec<Finding>, unread: &[String]| {
            CheckOutput {
                findings,
                probes: probes.max(1),
                completed: true,
                precondition: Precondition {
                    met: true,
                    detail: format!("{probes} specs of {app_dir_name} read"),
                },
            }
            .unless_unread(unread)
        };
        let axe_specs: Vec<&str> = texts.iter().filter(|(_, t)| AXE.is_match(t)).map(|(_, t)| t.as_str()).collect();
        if axe_specs.is_empty() {
            return done(
                vec![Finding::error(
                    "C33",
                    40,
                    &format!("{app_dir_name}/e2e"),
                    1,
                    "no e2e spec runs axe: nothing checks the windows for accessibility",
                    "Use axeViolations / axeEveryDialog of @decryp7/paddock-e2e in the app's specs, in both themes.",
                )],
                &unread,
            );
        }
        let mut out = Vec::new();
        let own = |suffix: &str| {
            files
                .iter()
                .find(|f| f.starts_with(&app_dir) && f.ends_with(suffix) && !f.contains("node_modules/"))
                .cloned()
        };
        let a11y = config.get("a11y");
        let contracts_file = a11y
            .get("contracts")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| own("/dialog-contracts.ts"))
            .or_else(|| own("/dialog-contracts.json"));
        let contracts_text = match &contracts_file {
            Some(f) => match ctx.read(f) {
                Some(t) => Some(t.to_string()),
                None if ctx.exists(f) => {
                    unread.push(f.clone());
                    None
                }
                None => None,
            },
            None => None,
        };
        if let (Some(file), Some(text)) = (&contracts_file, &contracts_text) {
            let ids = if file.ends_with(".ts") {
                ids_of_module(text)
            } else {
                ids_of_json(text)
            };
            let ids = match ids {
                Ok(ids) => ids,
                Err(e) => {
                    out.push(Finding::error(
                        "C33",
                        40,
                        file,
                        1,
                        format!("{file} is not readable ({e})"),
                        "Regenerate the dialog contracts.",
                    ));
                    return done(out, &unread);
                }
            };
            let all = axe_specs.iter().any(|t| EVERY_DIALOG.is_match(t));
            let empty = serde_json::Map::new();
            let skip = a11y.get("skip").and_then(Value::as_object).unwrap_or(&empty);
            if !all {
                for id in ids.iter().filter(|i| !skip.contains_key(i.as_str())) {
                    if !axe_specs.iter().any(|t| t.contains(id.as_str())) {
                        out.push(Finding::error(
                            "C33",
                            40,
                            file,
                            1,
                            format!("the dialog {id} is not checked with axe"),
                            format!(
                                "Call axeEveryDialog(page, contractsPath) in an e2e spec (covers every dialog, both themes), or name {id} in a spec that runs axe."
                            ),
                        ));
                    }
                }
            }
            for (id, why) in skip {
                if !ids.contains(id) {
                    out.push(Finding::warn(
                        "C33",
                        40,
                        "paddock.conformance.json",
                        1,
                        format!("a11y.skip names {id}, which is not a dialog any more"),
                        "Remove the entry.",
                    ));
                } else if why.as_str().is_none_or(|w| w.trim_matches(is_js_space).is_empty()) {
                    out.push(Finding::warn(
                        "C33",
                        40,
                        "paddock.conformance.json",
                        1,
                        format!("a11y.skip for {id} gives no reason"),
                        "Say why the dialog cannot be opened by its own window.",
                    ));
                }
            }
        }
        if !texts.iter().any(|(_, t)| KEYBOARD.is_match(t)) {
            out.push(Finding::warn(
                "C33",
                40,
                &format!("{app_dir_name}/e2e"),
                1,
                "no spec walks the keyboard-only flow (Tab order, reachability, Escape returns focus)",
                "Use expectTabOrder / expectReachableByKeyboard / expectEscapeReturnsFocus of @decryp7/paddock-e2e (WCAG 2.1.1, 2.1.2).",
            ));
        }
        if !texts.iter().any(|(_, t)| ACCENT.is_match(t)) {
            out.push(Finding::warn(
                "C33",
                40,
                &app_dir_name,
                1,
                "no test runs accentProblems on the app's accent colour",
                "Add a unit test: expect(accentProblems(cssRules(tokensCss), '<accent>')).toEqual([]) (@decryp7/paddock-ui/shell).",
            ));
        }
        done(out, &unread)
    }
}
