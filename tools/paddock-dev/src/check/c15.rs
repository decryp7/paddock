//! C15: no test or script uses the installed Google Chrome; CI requires the pinned test browser, so a skip is a failure. Catches T02,
//! T12 (441 GB of Chrome clones).
//!
//! Reads the test and script files ([`is_test_or_script`]; not the checks' own recorded answers, [`CHECK_FIXTURES`]); a line that names
//! the installed Chrome is an error. When a Playwright config is in the tree and no workflow sets `<APP>_REQUIRE_TEST_BROWSER` or uses
//! the `install-test-browser` action, a missing browser would skip instead of failing: a warning.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C15-installed-chrome.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c15-*.json` and `tests/it/check_c15.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::{head_units, rx, trim};
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::sync::LazyLock;

static CHROME: LazyLock<Regex> = LazyLock::new(|| {
    rx(
        r#"Google Chrome\.app|Google\\Chrome\\Application|Program Files[^'"`]*chrome\.exe|/usr/bin/google-chrome|google-chrome(?:-stable)?\b|channel\s*:\s*['"]chrome['"]|channel=['"]chrome['"]"#,
    )
});
static DOCS: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)docs/"));
static EXTENSION: LazyLock<Regex> = LazyLock::new(|| rx(r"\.(?:ts|mjs|js|cjs|sh|ps1|ya?ml|json)$"));
static SPEC: LazyLock<Regex> = LazyLock::new(|| rx(r"\.(?:spec|test)\.[mc]?[jt]s$"));
static FOLDER: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)(?:e2e|tests?|scripts|\.gitea)/"));
static PLAYWRIGHT: LazyLock<Regex> = LazyLock::new(|| rx(r"playwright\.config\."));
static COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*(?://|#|\*)"));
static REQUIRED: LazyLock<Regex> = LazyLock::new(|| rx(r"[A-Z_]*REQUIRE_TEST_BROWSER|\.gitea/actions/install-test-browser"));

/// The checks' own test data: the answers recorded for the checks' fixtures quote the sites they flag. They moved here from
/// `conformance/` (also not read) when the checks were ported (decision 371).
pub const CHECK_FIXTURES: &str = "tools/paddock-dev/tests/fixtures/check/";

/// Test and script files: specs, e2e folders, test folders, scripts, Playwright config, workflows.
pub fn is_test_or_script(f: &str) -> bool {
    if f.starts_with("conformance/") || f.starts_with(CHECK_FIXTURES) || DOCS.is_match(f) || f.ends_with(".md") {
        return false;
    }
    if !EXTENSION.is_match(f) {
        return false;
    }
    SPEC.is_match(f) || FOLDER.is_match(f) || PLAYWRIGHT.is_match(f)
}

/// The check.
pub struct C15;

impl Check for C15 {
    fn id(&self) -> &'static str {
        "C15"
    }

    fn rule(&self) -> u32 {
        7
    }

    fn title(&self) -> &'static str {
        "No installed Chrome in tests; the pinned test browser is required in CI"
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                ("app/e2e/a.spec.ts", "launch({ channel: 'chrome' });\n// channel: 'chrome'\n"),
                ("scripts/run.sh", "open \"/Applications/Google Chrome.app\"\n"),
                ("app/src/product.ts", "const c = '/Applications/Google Chrome.app';\n"),
                ("app/playwright.config.ts", "export default {}\n"),
                (
                    ".gitea/workflows/build.yml",
                    "jobs:\n  t:\n    steps:\n      - run: npx playwright test\n",
                ),
            ],
            expect: vec![(".gitea/workflows", 1), ("app/e2e/a.spec.ts", 1), ("scripts/run.sh", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut out = Vec::new();
        let files = ctx.files();
        let mut probes = 0;
        for f in files.iter().filter(|f| is_test_or_script(f)) {
            probes += 1;
            let text = ctx.read(f).map(|t| t.to_string()).unwrap_or_default();
            for (i, l) in text.split('\n').enumerate() {
                if CHROME.is_match(l) && !COMMENT.is_match(l) {
                    out.push(Finding::error(
                        "C15",
                        7,
                        f,
                        i + 1,
                        format!("references the installed Chrome: {}", head_units(trim(l), 100)),
                        "Use the pinned Chrome for Testing (install-test-browser) or an explicit env var, never the installed browser.",
                    ));
                }
            }
        }
        let uses_playwright = files.iter().any(|f| PLAYWRIGHT.is_match(f));
        if uses_playwright && !ctx.workflows().iter().any(|w| REQUIRED.is_match(&w.text)) {
            out.push(Finding::warn(
                "C15",
                7,
                ctx.config().str("workflowsDir"),
                1,
                "Playwright is used but no workflow sets <APP>_REQUIRE_TEST_BROWSER=1, so a missing browser skips instead of failing",
                "Set the REQUIRE_TEST_BROWSER env var in the CI test jobs.",
            ));
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} test and script files read"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_and_scripts_are_read_and_docs_and_conformance_are_not() {
        for f in [
            "app/e2e/a.spec.ts",
            "scripts/run.sh",
            "app/playwright.config.ts",
            ".gitea/workflows/a.yml",
            "x/tests/b.json",
        ] {
            assert!(is_test_or_script(f), "{f}");
        }
        for f in [
            "conformance/test/a.test.mjs",
            "docs/tests/a.ts",
            "app/e2e/README.md",
            "app/src/product.ts",
            "scripts/a.py",
        ] {
            assert!(!is_test_or_script(f), "{f}");
        }
    }
}
