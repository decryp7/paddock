//! C135: the test leak detector is switched off or narrowed only where a list says so (ER-21 class "a test fails for what an earlier
//! test left behind"; ER-46: lists only shrink). `installLeakDetector({ mode: 'off' })` judges nothing and `{ skip: [...] }` drops whole
//! kinds of check, so each is a hole in the detector. Flagged: a call of `installLeakDetector(` in a `.ts` file under `apps/` or `ui/`
//! whose argument object has `mode: 'off'` or a `skip:` key (the call's own text up to its closing parenthesis), unless the file has an
//! entry in `conformance/c135-allow.json` (a `path`, a `site` (`mode: 'off'` or `skip:`), a `reason` and a `count`, read by the shared
//! [`super::allow_list`]). The list is held to shrink-only against the merge base with the target branch by that reader: an entry added
//! by a branch is an error (one finding; the JavaScript host wrote a second, warning copy beside its own error). A file that cannot be
//! read is not measured; an allow file that cannot be read makes the check broken (one finding, nothing else).
//! Also flagged, with no allow entry: a spec line that sets the `ng-version` attribute by hand (a node faking a TestBed root).
//! Blocking (mode gate) since its first green run on the real tree, ci.yml run 8869 (cdd4c3d10, 2026-11-24; ER-41).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C135-leak-detector-opt-outs.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c135-*.json` and `tests/it/check_c135.rs` holds this check to them.

use super::allow_list::{self, Admit};
use super::finding::Finding;
use super::jsre::{LineIndex, rx};
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use regex::Regex;
use std::sync::LazyLock;

/// The allow file.
pub const ALLOW: &str = "conformance/c135-allow.json";
static TS: LazyLock<Regex> = LazyLock::new(|| rx(r"^(?:apps|ui)/.*\.ts$"));
static SKIP_DIRS: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|/)(?:node_modules|dist)/"));
static CALL: LazyLock<Regex> = LazyLock::new(|| rx(r"\binstallLeakDetector\s*\("));
static MODE_OFF: LazyLock<Regex> = LazyLock::new(|| rx(r#"\bmode\s*:\s*['"]off['"]"#));
static SKIP_KEY: LazyLock<Regex> = LazyLock::new(|| rx(r"\bskip\s*:"));
static SET_BY_CALL: LazyLock<Regex> = LazyLock::new(|| rx(r#"\bsetAttribute\s*\(\s*['"]ng-version['"]"#));
static SET_BY_ATTR: LazyLock<Regex> = LazyLock::new(|| rx(r#"\bng-version\s*=\s*["']"#));
const FIX: &str = "Fix the leak the suite makes (clear the timer, remove the node, reset the singleton) instead of switching the detector off; a suite that leaks on purpose, to test the detector or the kit, gets an entry in conformance/c135-allow.json with a reason.";
const BROKEN_FIX: &str = "Restore conformance/c135-allow.json: {\"allow\": [{\"path\": \"...\", \"site\": \"mode: 'off'\", \"reason\": \"...\", \"count\": 1}]}.";

/// One opt-out: its 1-based line and its site (`mode: 'off'` or `skip:`).
#[derive(Debug, PartialEq, Eq)]
pub struct OptOut {
    /// The line of the call.
    pub line: usize,
    /// The site text the allow list names.
    pub site: &'static str,
}

/// Every opt-out in `text`: the argument of each `installLeakDetector(` call, up to its closing parenthesis.
pub fn opt_outs(text: &str) -> Vec<OptOut> {
    let mut out = Vec::new();
    if !text.contains("installLeakDetector") {
        return out;
    }
    let lines = LineIndex::new(text);
    let bytes = text.as_bytes();
    for m in CALL.find_iter(text) {
        let start = m.end();
        let mut depth = 1;
        let mut i = start;
        while i < bytes.len() && depth > 0 {
            match bytes[i] {
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        let args = &text[start..i];
        let line = lines.line(m.start());
        if MODE_OFF.is_match(args) {
            out.push(OptOut { line, site: "mode: 'off'" });
        }
        if SKIP_KEY.is_match(args) {
            out.push(OptOut { line, site: "skip:" });
        }
    }
    out
}

/// The 1-based lines of `text` that set `ng-version` by hand: a node faking a TestBed root passes the detector's body check.
pub fn faked_roots(text: &str) -> Vec<usize> {
    if !text.contains("ng-version") {
        return Vec::new();
    }
    text.split('\n')
        .enumerate()
        .filter(|(_, l)| SET_BY_CALL.is_match(l) || SET_BY_ATTR.is_match(l))
        .map(|(i, _)| i + 1)
        .collect()
}

static SPEC: allow_list::Spec = allow_list::Spec {
    id: "C135",
    rule: 21,
    file: ALLOW,
    unseen: "a leak detector opt-out",
    restore: BROKEN_FIX,
    growth_blocks: true,
};

/// The check.
pub struct C135;

impl Check for C135 {
    fn id(&self) -> &'static str {
        "C135"
    }

    fn rule(&self) -> u32 {
        21
    }

    fn title(&self) -> &'static str {
        "The test leak detector is switched off only where listed"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn mode(&self) -> Mode {
        Mode::Gate
    }

    fn allow_list(&self) -> Option<&'static allow_list::Spec> {
        Some(&SPEC)
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    ALLOW,
                    "{\"allow\":[{\"path\":\"ui/ok.ts\",\"site\":\"mode: 'off'\",\"reason\":\"tests the detector itself\"}]}",
                ),
                ("ui/bad.ts", "x\ninstallLeakDetector({ mode: 'off' });\n"),
                ("ui/ok.ts", "installLeakDetector({ mode: 'off' });\n"),
                ("ui/fine.ts", "installLeakDetector({ mode: 'on' });\n"),
                ("docs/other.ts", "installLeakDetector({ mode: 'off' });\n"),
            ],
            expect: vec![("ui/bad.ts", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let (mut allow, ()) = match allow_list::read(ctx, &SPEC, allow_list::entries_only(ALLOW)) {
            Ok(read) => read,
            Err(broken) => return *broken,
        };
        let mut out = Vec::new();
        for f in ctx.files().iter() {
            if !TS.is_match(f) || SKIP_DIRS.is_match(f) {
                continue;
            }
            let text = match allow.read(ctx, f) {
                Ok(text) => text,
                Err(unread) => {
                    out.push(*unread);
                    continue;
                }
            };
            if f.ends_with(".spec.ts") {
                for line in faked_roots(&text) {
                    out.push(Finding::error(
                        "C135",
                        21,
                        f,
                        line,
                        "sets `ng-version` by hand: a node that fakes a TestBed root slips past the leak detector (it only exempts roots carrying Angular's own version)",
                        "Leave the node to the detector (a local LeakDetector shows it named and removed), or use a real TestBed fixture.",
                    ));
                }
            }
            for OptOut { line, site } in opt_outs(&text) {
                let message = match allow.admit(f, |s| s == site) {
                    Admit::Allowed => continue,
                    Admit::Beyond | Admit::Unlisted => format!("switches the leak detector off with `{site}` and is not in {ALLOW}"),
                };
                out.push(Finding::error("C135", 21, f, line, message, FIX));
            }
        }
        allow.output(ctx, out)
    }
}
