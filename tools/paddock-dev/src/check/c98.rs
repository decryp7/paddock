//! C98: a store's temporary opt-out of the read retry ends on time (ADR 0058, rule 30). In the shared UI (`ui/projects/paddock-ui`,
//! specs skipped), a `withRequestStatus({ retry: false, kind: 'temporary', ... })` names `until`, the date (YYYY-MM-DD) by which the
//! store adopts the retry; a missing date, or one before today, is an error. The unit spec `request-status-stores.spec.ts` checks the
//! declaration itself; the calendar lives here, so the unit suite never turns red by date. Today is the run's own date
//! ([`Ctx::today`]), never the clock. Adopt the retry (`retry: true`), or move the date with a reason in the commit.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C98-read-retry-optouts.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c98-*.json` and `tests/it/check_c98.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::{LineIndex, rx};
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::sync::LazyLock;

static SOURCE: LazyLock<Regex> = LazyLock::new(|| rx(r"^ui/projects/paddock-ui/.*\.ts$"));
static SKIP: LazyLock<Regex> = LazyLock::new(|| rx(r"\.spec\.ts$|(^|/)(e2e|node_modules|dist)/"));
static TEMPORARY: LazyLock<Regex> = LazyLock::new(|| rx(r"kind:\s*'temporary'"));
static UNTIL: LazyLock<Regex> = LazyLock::new(|| rx(r"until:\s*'(\d{4}-\d{2}-\d{2})'"));
const CALL: &str = "withRequestStatus(";

/// One temporary opt-out: its 1-based line and its `until` date (`None` when missing or not YYYY-MM-DD).
#[derive(Debug, PartialEq, Eq)]
pub struct OptOut {
    /// The line of the call.
    pub line: usize,
    /// The declared end date.
    pub until: Option<String>,
}

/// The temporary opt-outs of a file.
pub fn temporary_opt_outs(text: &str) -> Vec<OptOut> {
    let lines = LineIndex::new(text);
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = text[from..].find(CALL) {
        let at = from + rel;
        let call = match text[at..].find("})") {
            Some(end) => &text[at..at + end + 2],
            None => &text[at..],
        };
        if TEMPORARY.is_match(call) {
            out.push(OptOut {
                line: lines.line(at),
                until: UNTIL.captures(call).map(|c| c[1].to_string()),
            });
        }
        // The next search starts one character after this call's start, as the JavaScript does.
        from = at + text[at..].chars().next().map_or(1, char::len_utf8);
    }
    out
}

/// The check.
pub struct C98;

impl Check for C98 {
    fn id(&self) -> &'static str {
        "C98"
    }

    fn rule(&self) -> u32 {
        30
    }

    fn title(&self) -> &'static str {
        "temporary opt-outs of the read retry end on time"
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "ui/projects/paddock-ui/src/a.ts",
                    "x\nwithRequestStatus({ retry: false, kind: 'temporary' });\n",
                ),
                (
                    "ui/projects/paddock-ui/src/b.ts",
                    "withRequestStatus({ retry: false, kind: 'temporary', until: '2999-01-01' });\n",
                ),
                (
                    "ui/projects/paddock-ui/src/c.spec.ts",
                    "withRequestStatus({ retry: false, kind: 'temporary' });\n",
                ),
            ],
            expect: vec![("ui/projects/paddock-ui/src/a.ts", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let today = ctx.today();
        let mut out = Vec::new();
        let mut unread: Vec<String> = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter() {
            if !SOURCE.is_match(f) || SKIP.is_match(f) {
                continue;
            }
            let Some(text) = ctx.read(f) else {
                unread.push(f.to_string());
                continue;
            };
            probes += 1;
            if !text.contains(CALL) {
                continue;
            }
            for OptOut { line, until } in temporary_opt_outs(&text) {
                match until {
                    None => out.push(Finding::error(
                        "C98",
                        30,
                        f,
                        line,
                        "a temporary opt-out of the read retry has no `until` date (YYYY-MM-DD)",
                        "Add `until: 'YYYY-MM-DD'`, the date by which the store adopts `retry: true` (ADR 0058).",
                    )),
                    Some(until) if until.as_str() < today => out.push(Finding::error(
                        "C98",
                        30,
                        f,
                        line,
                        format!("the temporary opt-out of the read retry ran out: {until} has passed"),
                        "Adopt the retry (`retry: true` and the declared read handle, ADR 0058), or move the date with the reason in the commit.",
                    )),
                    Some(_) => {}
                }
            }
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} paddock-ui sources read"),
            },
        }
        .unless_unread(&unread)
    }
}
