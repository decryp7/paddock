//! C156 (ER-21 class "axe read colours mid-motion": Pitwall run 8134 read a row half-way into the dark theme; Debrief's a11y.e2e.ts:6
//! read the Inspector's slide-in half-way in debrief.yml runs 8297, 8300, 8373, 8426, 8547, 8556 and 8643). paddock-e2e's `withPageStill`
//! holds the page still for a scan (no transitions, finite animations at their end, reduced motion), and `axeViolations` scans through
//! it. An axe scan in an e2e spec or helper runs through one of them. Flagged, in a TypeScript file under `apps/<app>/app/e2e/`,
//! `ui/e2e/` or the kit (`ui/projects/paddock-e2e/`) that names AxeBuilder: a call of `.analyze(` that is not inside the argument list
//! of a `withPageStill(` call (code only: comments and string contents are masked). A site that must scan a moving page on purpose
//! carries `// conformance: axe-still — <why>` on its line or the line above. Limit: no parser; a builder passed to a function that
//! calls `.analyze()` elsewhere is judged where `.analyze(` stands. A file that cannot be read is not measured (ER-33).
//! ER-41: blocking (mode gate) since its first green run on the real tree, ci.yml run 8869 (cdd4c3d10, 2026-11-24).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C156-axe-scan-held-still.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c156-*.json` and `tests/it/check_c156.rs` holds this check to them.

use super::c71::mask_ts;
use super::finding::Finding;
use super::jsre::{has_reason, rx};
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx};
use regex::Regex;
use std::sync::LazyLock;

static FILE: LazyLock<Regex> = LazyLock::new(|| rx(r"^(?:apps/[^/]+/app/e2e/.+|ui/e2e/.+|ui/projects/paddock-e2e/.+)\.ts$"));
static WAIVER: LazyLock<Regex> = LazyLock::new(|| rx(r"conformance:\s*axe-still\s*([—–-]+)"));
static ANALYZE: LazyLock<Regex> = LazyLock::new(|| rx(r"\.analyze\s*\("));
const STILL: &str = "withPageStill(";

/// Whether byte `at` of `code` (masked) lies inside the argument list of the nearest `withPageStill(` call before it.
fn inside_still(code: &str, at: usize) -> bool {
    let Some(open) = code[..(at + STILL.len()).min(code.len())].rfind(STILL) else {
        return false;
    };
    let mut depth = 0i64;
    for b in code.as_bytes()[open + STILL.len() - 1..at].iter() {
        if *b == b'(' {
            depth += 1;
        } else if *b == b')' {
            depth -= 1;
            if depth == 0 {
                return false;
            }
        }
    }
    depth > 0
}

/// The 1-based lines of the `.analyze(` calls in code that do not run inside `withPageStill(` and carry no `axe-still` waiver.
pub fn scans_not_held_still(text: &str) -> Vec<usize> {
    let lines: Vec<&str> = text.split('\n').collect();
    let code = mask_ts(text);
    let mut out = Vec::new();
    for m in ANALYZE.find_iter(&code) {
        if inside_still(&code, m.start()) {
            continue;
        }
        let line = code[..m.start()].matches('\n').count();
        let here = lines.get(line).copied().unwrap_or("");
        let above = if line >= 1 {
            lines.get(line - 1).copied().unwrap_or("")
        } else {
            ""
        };
        if has_reason(here, &WAIVER) || has_reason(above, &WAIVER) {
            continue;
        }
        out.push(line + 1);
    }
    out
}

/// The check.
pub struct C156;

impl Check for C156 {
    fn id(&self) -> &'static str {
        "C156"
    }

    fn rule(&self) -> u32 {
        21
    }

    fn title(&self) -> &'static str {
        "An axe scan in an e2e spec runs with the page held still (withPageStill or axeViolations)"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "ui/e2e/a.spec.ts",
                    "import AxeBuilder from '@axe-core/playwright';\nawait new AxeBuilder({ page }).analyze();\n",
                ),
                (
                    "ui/e2e/b.spec.ts",
                    "import AxeBuilder from '@axe-core/playwright';\nawait withPageStill(page, () => new AxeBuilder({ page }).analyze());\n",
                ),
                (
                    "ui/src/c.ts",
                    "import AxeBuilder from '@axe-core/playwright';\nawait new AxeBuilder({ page }).analyze();\n",
                ),
            ],
            expect: vec![("ui/e2e/a.spec.ts", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut out = Vec::new();
        let mut unread = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter() {
            if !FILE.is_match(f) {
                continue;
            }
            probes += 1;
            let Some(text) = ctx.read(f) else {
                unread.push(f.clone());
                continue;
            };
            if !text.contains("AxeBuilder") {
                continue;
            }
            for line in scans_not_held_still(&text) {
                out.push(Finding::error(
                    "C156",
                    21,
                    f,
                    line,
                    "runs an axe scan without holding the page still: a transition or animation running during the scan reads as low contrast (Pitwall run 8134, Debrief runs 8297 to 8643)",
                    "Use `axeViolations(page, options)` from @decryp7/paddock-e2e, or wrap the scan: `withPageStill(page, () => builder.analyze())`; if the page must move during the scan, add `// conformance: axe-still — <why>`.",
                ));
            }
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} e2e TypeScript files read"),
            },
        }
        .unless_unread(&unread)
    }
}
