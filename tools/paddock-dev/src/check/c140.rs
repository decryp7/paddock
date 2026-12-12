//! C140: every `// per-item: <reason>` opt-out of the ESLint rule `paddock/no-backend-call-in-loop` (eslint/src/rules; PRINCIPLES, Bulk
//! APIs; the bulk-API redesign's G5) is counted in a list that only shrinks (ER-46), the way C135 counts the leak detector's opt-outs.
//! An opt-out keeps one backend call per item on purpose, so each is a cost someone accepted: the list makes the total visible and
//! growth a decision. Flagged, in a `.ts` file under `apps/` or `ui/` (specs, e2e and node_modules skipped): an opt-out comment (`//` or
//! `/* */`) whose file has no entry in `conformance/c140-allow.json` (a `path`, the site `per-item`, a `reason` and a `count`, read by the
//! shared [`super::allow_list`]), and one whose reason has fewer than three words (the lint refuses it too). The shared reader holds the
//! list to shrink-only against the merge base: an entry added by a branch is a finding. A file that cannot be read is not measured; an
//! allow file that cannot be read makes the check broken (one finding, nothing else).
//! Blocking (mode gate) since its first green run on the real tree, ci.yml run 8869 (cdd4c3d10, 2026-11-24; ER-41).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C140-per-item-opt-outs.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c140-*.json` and `tests/it/check_c140.rs` holds this check to them.

use super::allow_list::{self, Admit};
use super::finding::Finding;
use super::jsre::{LineIndex, rx};
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use regex::Regex;
use std::sync::LazyLock;

/// The allow file.
pub const ALLOW: &str = "conformance/c140-allow.json";
/// The shortest reason the lint takes: three words.
pub const MIN_WORDS: usize = 3;
static TS: LazyLock<Regex> = LazyLock::new(|| rx(r"^(?:apps|ui)/.*\.ts$"));
static SKIP: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|/)(?:node_modules|dist|e2e)/|\.spec\.ts$"));
/// An opt-out comment: `//` or `/*`, then `per-item:` and the reason up to the end of the line or the comment.
static OPT_OUT: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)(?://|/\*)\s*per-item:[ \t]*([^\n]*?)\s*(?:\*/|$)"));
const FIX: &str = "Add a bulk command that takes every item (PRINCIPLES, Bulk APIs) and remove the opt-out; an opt-out that must stay gets an entry in conformance/c140-allow.json (path, site \"per-item\", reason, count), which needs the user's yes (ER-46).";
const BROKEN_FIX: &str =
    "Restore conformance/c140-allow.json: {\"allow\": [{\"path\": \"...\", \"site\": \"per-item\", \"reason\": \"...\", \"count\": 1}]}.";

/// One opt-out comment: its 1-based line, its reason, and whether the reason is shorter than [`MIN_WORDS`] words.
#[derive(Debug, PartialEq, Eq)]
pub struct OptOut {
    /// The line of the comment.
    pub line: usize,
    /// The reason, trimmed.
    pub reason: String,
    /// Fewer than [`MIN_WORDS`] words.
    pub short: bool,
}

/// Every per-item opt-out comment in `text`.
pub fn opt_outs(text: &str) -> Vec<OptOut> {
    if !text.contains("per-item:") {
        return Vec::new();
    }
    let lines = LineIndex::new(text);
    OPT_OUT
        .captures_iter(text)
        .map(|c| {
            let at = c.get(0).map_or(0, |m| m.start());
            let reason = c[1].trim().to_string();
            OptOut {
                line: lines.line(at),
                short: reason.split_whitespace().count() < MIN_WORDS,
                reason,
            }
        })
        .collect()
}

static SPEC: allow_list::Spec = allow_list::Spec {
    id: "C140",
    rule: 21,
    file: ALLOW,
    unseen: "a per-item opt-out",
    restore: BROKEN_FIX,
    growth_blocks: true,
};

/// The check.
pub struct C140;

impl Check for C140 {
    fn id(&self) -> &'static str {
        "C140"
    }

    fn rule(&self) -> u32 {
        21
    }

    fn title(&self) -> &'static str {
        "Every per-item opt-out of the bulk-call lint is counted in a list that only shrinks"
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
                    "{\"allow\":[{\"path\":\"ui/ok.ts\",\"site\":\"per-item\",\"reason\":\"one call per file by design\"}]}",
                ),
                ("ui/bad.ts", "x\n// per-item: one call per row here\n"),
                ("ui/ok.ts", "// per-item: one call per row here\n"),
                ("ui/ok.spec.ts", "// per-item: one call per row here\n"),
                ("docs/other.ts", "// per-item: one call per row here\n"),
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
            if !TS.is_match(f) || SKIP.is_match(f) {
                continue;
            }
            let text = match allow.read(ctx, f) {
                Ok(text) => text,
                Err(unread) => {
                    out.push(*unread);
                    continue;
                }
            };
            for OptOut { line, reason, short } in opt_outs(&text) {
                if short {
                    out.push(Finding::error(
                        "C140",
                        21,
                        f,
                        line,
                        format!("a per-item opt-out with a reason of fewer than {MIN_WORDS} words (`{reason}`)"),
                        "Say why this call must stay one per item, in a sentence.",
                    ));
                }
                match allow.admit(f, |s| s == "per-item") {
                    Admit::Allowed => {}
                    Admit::Beyond | Admit::Unlisted => out.push(Finding::error(
                        "C140",
                        21,
                        f,
                        line,
                        format!("keeps a backend call per item (`// per-item:`) and is not in {ALLOW}"),
                        FIX,
                    )),
                }
            }
        }
        allow.output(ctx, out)
    }
}
