//! C61 (report-only: warnings): an app loads the family's Material bridge and no Material theme of its own. Angular Material's
//! `mat.theme` (22.2.4) emits density tokens only when the scale is not 0, so an app that loads no `paddock-ui/css/material.css` gets
//! Material's own sizes (fields 56px tall, large type, pill buttons: Pitcrew's Appearance page), and an app with its own `mat.theme` at
//! another density (Pitwall: -2 on :root) fights the bridge. The shared surfaces carry the family geometry on `body` (`_material.scss`),
//! but an app should still not carry a second theme. Reads only `projects.*.architect.build.options.styles` (not configurations, not
//! `@use`d partials). A family-section `--mat-*` token set on an app's `:root` or `html` is dead (the body section wins): apps tune
//! through `--pd-*`. A file that exists but cannot be read is not measured (ER-33).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C61-material-bridge.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c61-*.json` and `tests/it/check_c61.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::rx;
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx, Mode};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

static BRIDGE: LazyLock<Regex> = LazyLock::new(|| rx(r"paddock-ui/css/material\.css$"));
static THEME_CALL: LazyLock<Regex> =
    LazyLock::new(|| rx(r"\bmat\.(theme|all-component-themes|all-component-typographies|core|density|define-theme)\s*\("));
static THEME_INCLUDE: LazyLock<Regex> = LazyLock::new(|| rx(r"@include\s+mat\.(theme|all-component-\w+|core)\b"));

/// The style entries of every build target of an `angular.json`, or `None` when it is not JSON.
pub fn style_entries(angular_json: &str) -> Option<Vec<String>> {
    let json: Value = serde_json::from_str(angular_json).ok()?;
    let mut out = Vec::new();
    let projects: Vec<&Value> = match json.get("projects") {
        Some(Value::Object(m)) => m.values().collect(),
        Some(Value::Array(a)) => a.iter().collect(),
        _ => Vec::new(),
    };
    for project in projects {
        let styles = project.pointer("/architect/build/options/styles").and_then(Value::as_array);
        for s in styles.into_iter().flatten() {
            out.push(match s {
                Value::String(s) => s.clone(),
                other => other.get("input").and_then(Value::as_str).unwrap_or("").to_string(),
            });
        }
    }
    Some(out)
}

/// Whether a stylesheet source declares a Material theme of its own (`mat.theme`, `mat.all-component-themes`, `mat.core`).
pub fn own_theme(scss: &str) -> bool {
    THEME_CALL.is_match(scss) || THEME_INCLUDE.is_match(scss)
}

/// The check.
pub struct C61;

impl Check for C61 {
    fn id(&self) -> &'static str {
        "C61"
    }

    fn rule(&self) -> u32 {
        47
    }

    fn title(&self) -> &'static str {
        "The app loads the family Material bridge and has no Material theme of its own"
    }

    fn mode(&self) -> Mode {
        Mode::ReportOnly
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "app/angular.json",
                    "{\"projects\":{\"app\":{\"architect\":{\"build\":{\"options\":{\"styles\":[\"src/styles.scss\"]}}}}}}",
                ),
                ("app/src/styles.scss", "a { color: red; }\n"),
                ("app/src/theme.scss", "html { @include mat.theme((density: 0)); }\n"),
                ("app/e2e/x.scss", "html { @include mat.theme((density: 0)); }\n"),
            ],
            expect: vec![("app/angular.json", 1), ("app/src/theme.scss", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let app_dir = ctx.config().str("appDir").to_string();
        let angular = format!("{app_dir}/angular.json");
        let Some(text) = ctx.read(&angular) else {
            if ctx.exists(&angular) {
                return CheckOutput::not_applicable("").unless_unread(&[angular]);
            }
            return CheckOutput::not_applicable(&format!("no {angular}: the app has no Angular UI"));
        };
        let mut findings = Vec::new();
        let mut unread = Vec::new();
        let mut probes = 1;
        if let Some(styles) = style_entries(&text)
            && !styles.iter().any(|s| BRIDGE.is_match(s))
        {
            findings.push(Finding::warn(
                "C61",
                47,
                &angular,
                1,
                format!("{angular} loads no paddock-ui css/material.css: Material draws with its own sizes (56px fields, large type, pill buttons)"),
                "Add \"../../../ui/dist/paddock-ui/css/material.css\" (after paddock.css and controls.css) to the build styles, as Dyno does.",
            ));
        }
        let src = format!("{app_dir}/src/");
        for file in ctx.files().iter() {
            if !file.starts_with(&src) || !file.ends_with(".scss") {
                continue;
            }
            probes += 1;
            let Some(scss) = ctx.read(file) else {
                unread.push(file.clone());
                continue;
            };
            if own_theme(&scss) {
                findings.push(Finding::warn(
                    "C61",
                    47,
                    file,
                    1,
                    format!("{file} declares a Material theme of its own (mat.theme or another mat.* theme mixin): it competes with the family bridge"),
                    "Remove it and load paddock-ui css/material.css, which is the one Material theme (Material 3 mapped to the --pd-* tokens).",
                ));
            }
        }
        CheckOutput {
            findings,
            probes,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{angular} and {} stylesheets read", probes - 1),
            },
        }
        .unless_unread(&unread)
    }
}
