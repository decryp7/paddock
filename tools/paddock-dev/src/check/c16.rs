//! C16: no spec, e2e file or mock hard-codes the current app version (rule 6). Catches T04, U08 (Debrief's 0.1.0, Dyno's spec).
//!
//! Reads the app version from its single source ([`super::util::version::app_version`]) and the JavaScript and TypeScript specs and
//! mocks under the app's `appDir` and `tauriDir`. A spec is flagged for a mention next to app info, about or update status, or written
//! as `Version x`; a mock for an assignment to an app-version key, or to `version` next to app info or update status.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C16-hardcoded-version.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c16-*.json` and `tests/it/check_c16.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::{head_units, rx, trim};
use super::record::Precondition;
use super::util::version::app_version;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::sync::LazyLock;

static SPEC_NAME: LazyLock<Regex> = LazyLock::new(|| rx(r"\.(?:spec|test)\.[mc]?[jt]sx?$"));
static SPEC_FOLDER: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)(?:e2e|tests?)/[^\n\r\u{2028}\u{2029}]*\.[mc]?[jt]sx?$"));
static MOCK_PATH: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)[^/]*mock[^/]*(?:/|\.[mc]?[jt]s$)"));
static JS_TS: LazyLock<Regex> = LazyLock::new(|| rx(r"\.[mc]?[jt]s$"));
static JS_TSX: LazyLock<Regex> = LazyLock::new(|| rx(r"\.[mc]?[jt]sx?$"));
static GENERATED: LazyLock<Regex> = LazyLock::new(|| rx(r"\.generated\."));
static COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*(?://|\*)"));
static APP_KEY: LazyLock<Regex> = LazyLock::new(|| rx(r#"\b(?:currentVersion|appVersion|app_version)\s*:\s*['"`]"#));
static PLAIN_KEY: LazyLock<Regex> = LazyLock::new(|| rx(r#"\bversion\s*:\s*['"`]"#));
static NEAR_APP: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)app[^\n\r\u{2028}\u{2029}]?info|about|updat|appStatus"));
static NEAR_SPEC: LazyLock<Regex> = LazyLock::new(|| {
    rx(r"(?i)app[^\n\r\u{2028}\u{2029}]?info|about|currentVersion|appVersion|app_version|\.info\(\)|appUpdate|updatesAvailable|appStatus")
});

fn is_spec(f: &str) -> bool {
    SPEC_NAME.is_match(f) || SPEC_FOLDER.is_match(f)
}

fn is_mock(f: &str) -> bool {
    MOCK_PATH.is_match(f) && JS_TS.is_match(f)
}

/// The check.
pub struct C16;

impl Check for C16 {
    fn id(&self) -> &'static str {
        "C16"
    }

    fn rule(&self) -> u32 {
        6
    }

    fn title(&self) -> &'static str {
        "No test or mock hard-codes the current app version"
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                ("app/src-tauri/tauri.conf.json", "{\"version\": \"1.2.3\"}\n"),
                (
                    "app/src/about.spec.ts",
                    "it('about', () => {\n  expect(about.version).toBe('1.2.3');\n});\n",
                ),
                (
                    "app/src/mock-backend.ts",
                    "export const info = { appVersion: '1.2.3' };\n// appVersion: '1.2.3'\n",
                ),
                ("app/src/main.ts", "const appVersion = '1.2.3';\n"),
            ],
            expect: vec![("app/src/about.spec.ts", 2), ("app/src/mock-backend.ts", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let tauri_dir = ctx.config().str("tauriDir").to_string();
        let refused = |finding: Finding| CheckOutput {
            findings: vec![finding],
            probes: 1,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: "no app version (reported)".to_string(),
            },
        };
        let version = match app_version(ctx) {
            Ok(Some(version)) => version,
            Ok(None) => {
                return refused(Finding::error(
                    "C16",
                    6,
                    &tauri_dir,
                    1,
                    "cannot read the app version, so nothing can be compared",
                    "Write the version in tauri.conf.json or package.json.",
                ));
            }
            Err(broken) => return refused(Finding::not_looked_at("C16", 6, &broken.file, 1, &broken.why)),
        };
        let esc = version.replace('.', "\\.");
        let quoted = rx(&format!(r#"['"`]{esc}['"`]|\bv?{esc}\b"#));
        let version_word = rx(&format!(r"\bVersion\s+v?{esc}\b"));
        let roots = [format!("{}/", ctx.config().str("appDir")), format!("{tauri_dir}/")];
        let mut out = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter() {
            if !roots.iter().any(|r| f.starts_with(r.as_str())) || !JS_TSX.is_match(f) || GENERATED.is_match(f) {
                continue;
            }
            let spec = is_spec(f);
            let mock = !spec && is_mock(f);
            if !spec && !mock {
                continue;
            }
            probes += 1;
            let text = ctx.read(f).map(|t| t.to_string()).unwrap_or_default();
            let lines: Vec<&str> = text.split('\n').collect();
            for (i, l) in lines.iter().enumerate() {
                if !quoted.is_match(l) || COMMENT.is_match(l) {
                    continue;
                }
                let near = lines[i.saturating_sub(3)..=i].join(" ");
                let app_key = APP_KEY.is_match(l);
                let plain_key = PLAIN_KEY.is_match(l) && NEAR_APP.is_match(&near);
                let spec_about = spec && (version_word.is_match(l) || NEAR_SPEC.is_match(&near));
                if (spec && (spec_about || app_key)) || (!spec && (app_key || plain_key)) {
                    out.push(Finding::error(
                        "C16",
                        6,
                        f,
                        i + 1,
                        format!("hard-codes the app version {version}: {}", head_units(trim(l), 90)),
                        "Read the version from its single source (tauri.conf.json / package.json) and assert only its shape.",
                    ));
                }
            }
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} specs and mocks read against version {version}"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs_and_mocks_are_told_by_their_paths() {
        for f in ["app/src/a.spec.ts", "app/e2e/x/b.ts", "app/tests/c.mjs", "app/src/d.test.tsx"] {
            assert!(is_spec(f), "{f}");
        }
        for f in ["app/src/mock-backend.ts", "app/src/mocks/a.ts", "app/mock/b.mjs"] {
            assert!(!is_spec(f) && is_mock(f), "{f}");
        }
        assert!(!is_mock("app/src/mocks/a.tsx"));
        assert!(!is_spec("app/src/main.ts") && !is_mock("app/src/main.ts"));
    }

    #[test]
    fn the_message_cuts_at_ninety_utf16_units() {
        assert_eq!(head_units(&"é".repeat(100), 90).chars().count(), 90);
        assert_eq!(head_units("ab", 90), "ab");
    }
}
