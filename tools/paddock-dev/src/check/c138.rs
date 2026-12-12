//! C138: a scroller whose position our code computes makes no scroll moves of its own (family ADR 0105; ER-21, the class: ADR 0072's
//! bug 3, a write clamped before the spacer grew, and Debrief's "resize while not pinned" row, CSS scroll anchoring moved the view two
//! rows; both in a virtual grid). In the TypeScript of `apps/*/` and `ui/projects/` (specs, tests, e2e and the e2e kit skipped), a write
//! of the scroll position is `scrollTop`/`scrollLeft` assigned (`.x` or `['x']`, with `=`, `+=`, `-=`, `||=`, `&&=`, `??=`, or
//! `Object.assign(el, { scrollTop })`), or a call of `scrollTo(`/`scrollBy(` on an element (any receiver, also `?.`, `)` and `]`, except
//! `window`, `document` and `globalThis`) or of the CDK's `scrollToOffset(`/`scrollToIndex(`. A component file with one passes when its
//! template (inline or `templateUrl`) or its styles carry the shared style, read with comments (TypeScript and HTML) blanked: the
//! `pdOwnedScroll` directive (`@decryp7/paddock-ui/scroll`), the `pd-owned-scroll` class or `owned-scroll` mixin (`_base.scss`), or a
//! `cdk-virtual-scroll-viewport` (the CDK sets the same two properties on it). Anything else carries `// conformance: owned-scroll — <why>`
//! on the line or on a comment-only line above: a helper that scrolls an element it is given, a third-party element, and a chat log or
//! assistant log, which keeps the browser's anchoring on purpose (ADR 0105 decision 2: it keeps the reader's place).
//!
//! Accepted gaps (not seen): `scrollIntoView` (it scrolls every ancestor, and the element it reveals is not the scroller),
//! `Renderer2.setProperty(el, 'scrollTop', ..)`, and per file, not per element: a component with two scrollers passes when either carries
//! the style. The reasoned waivers are listed in one warning, as C115 does. A source, or a template or stylesheet it names, that exists
//! but cannot be read is not measured (ER-33). ER-41: blocking (mode gate) since its first green run on the real tree, ci.yml run 9030
//! (b3ad2dd2d, 2026-11-25).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C138-owned-scroll.mjs`, retired with decision 371): its answers are recorded
//! in `tests/fixtures/check/recorded/c138-*.json` and `tests/it/check_c138.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::{before_units, has_reason, rx};
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

static SOURCE: LazyLock<Regex> = LazyLock::new(|| rx(r"^(apps/[^/]+/|ui/projects/).*\.ts$"));
static SKIP: LazyLock<Regex> = LazyLock::new(|| {
    rx(r"\.spec\.ts$|\.test\.ts$|\.d\.ts$|(^|/)(e2e|e2e-tauri|node_modules|dist|scripts|test|testing)/|^ui/projects/paddock-e2e/")
});
static WAIVER: LazyLock<Regex> = LazyLock::new(|| rx(r"conformance:\s*owned-scroll\s*([—–-]+)"));
static BARE_WAIVER: LazyLock<Regex> = LazyLock::new(|| rx(r"conformance:\s*owned-scroll"));
static MARKER: LazyLock<Regex> =
    LazyLock::new(|| rx(r"\bpdOwnedScroll\b|\bpd-owned-scroll\b|@include\s+[\w.-]*owned-scroll\b|<cdk-virtual-scroll-viewport\b"));
/// The property write without JavaScript's `(?![=>])` after a bare `=`, which [`scroll_writes`] applies by hand.
static PROP_WRITE: LazyLock<Regex> =
    LazyLock::new(|| rx(r#"(?:\.\s*(scrollTop|scrollLeft)\b|\[\s*['"](scrollTop|scrollLeft)['"]\s*\])\s*(=|\+=|-=|\|\|=|&&=|\?\?=)"#));
static ASSIGN_WRITE: LazyLock<Regex> = LazyLock::new(|| rx(r"Object\.assign\s*\([^)]*?\{[^}]*?\b(scrollTop|scrollLeft)\b"));
static CALL_WRITE: LazyLock<Regex> = LazyLock::new(|| rx(r"(\?\.|\.)\s*(scrollTo|scrollBy)\s*\("));
static CDK_WRITE: LazyLock<Regex> = LazyLock::new(|| rx(r"(\?\.|\.)\s*(scrollToOffset|scrollToIndex)\s*\("));
static PAGE: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|[^\w$.])(window|document|globalThis)\s*$"));
static ABOVE_COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*(//|\*|/\*)"));
static URL: LazyLock<Regex> = LazyLock::new(|| rx(r#"(?:templateUrl|styleUrl)\s*:\s*['"]([^'"]+)['"]"#));
static URLS: LazyLock<Regex> = LazyLock::new(|| rx(r"styleUrls\s*:\s*\[([^\]]*)\]"));
static QUOTED: LazyLock<Regex> = LazyLock::new(|| rx(r#"['"]([^'"]+)['"]"#));
/// JavaScript's `<!--[\s\S]*?-->`.
static HTML_COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(r"(?s)<!--.*?-->"));
static COMPONENT: LazyLock<Regex> = LazyLock::new(|| rx(r"@Component\s*\("));
static PREFILTER: LazyLock<Regex> = LazyLock::new(|| rx(r"scroll(Top|Left|To|By)"));
const FIX: &str = "Put `pdOwnedScroll` (`@decryp7/paddock-ui/scroll`) on the scroller in the template (or the `pd-owned-scroll` class / `owned-scroll` mixin in its styles); a helper or a third-party element carries `// conformance: owned-scroll — <why>`.";

fn blank(s: &str) -> String {
    s.chars().map(|c| if c == '\n' { '\n' } else { ' ' }).collect()
}

/// The text with comments blanked (newlines kept, so lines stay). Strings and template literals stay (a template is markup the writes
/// never match), and `//` inside a string is not a comment. HTML comments inside a template literal are blanked too.
pub fn mask_comments(text: &str) -> String {
    let t: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let slice = |a: usize, b: usize| t[a..b].iter().collect::<String>();
    while i < t.len() {
        let c = t[i];
        let n = t.get(i + 1).copied();
        if c == '/' && n == Some('/') {
            let stop = t[i..].iter().position(|x| *x == '\n').map_or(t.len(), |p| i + p);
            out.push_str(&blank(&slice(i, stop)));
            i = stop;
        } else if c == '/' && n == Some('*') {
            let stop = (i + 2..t.len().saturating_sub(1))
                .find(|&k| t[k] == '*' && t[k + 1] == '/')
                .map_or(t.len(), |k| k + 2);
            out.push_str(&blank(&slice(i, stop)));
            i = stop;
        } else if c == '\'' || c == '"' || c == '`' {
            let mut j = i + 1;
            while j < t.len() && t[j] != c {
                if t[j] == '\\' {
                    j += 1;
                } else if c != '`' && t[j] == '\n' {
                    break;
                }
                j += 1;
            }
            let lit = slice(i, (j + 1).min(t.len()));
            if c == '`' {
                out.push_str(&HTML_COMMENT.replace_all(&lit, |m: &regex::Captures| blank(&m[0])));
            } else {
                out.push_str(&lit);
            }
            i = j + 1;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// How a write is waived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waived {
    /// Not at all.
    No,
    /// By a comment with a reason.
    Reason,
    /// By a comment without one.
    NoReason,
}

/// One scroll-position write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Write {
    /// The 1-based line.
    pub line: usize,
    /// The property or method.
    pub what: String,
    /// Its waiver.
    pub waived: Waived,
}

/// The scroll-position writes of a file, by line (one per line).
pub fn scroll_writes(text: &str) -> Vec<Write> {
    let masked = mask_comments(text);
    let lines: Vec<&str> = text.split('\n').collect();
    let mut hits: Vec<(usize, String)> = Vec::new();
    for c in PROP_WRITE.captures_iter(&masked) {
        let op = c.get(3).map_or("", |m| m.as_str());
        let end = c.get(0).map_or(0, |m| m.end());
        if op == "=" && matches!(masked[end..].chars().next(), Some('=' | '>')) {
            continue;
        }
        let what = c.get(1).or_else(|| c.get(2)).map_or("", |m| m.as_str());
        hits.push((c.get(0).map_or(0, |m| m.start()), what.to_string()));
    }
    for c in ASSIGN_WRITE.captures_iter(&masked) {
        hits.push((c.get(0).map_or(0, |m| m.start()), c[1].to_string()));
    }
    for c in CALL_WRITE.captures_iter(&masked) {
        let at = c.get(0).map_or(0, |m| m.start());
        if PAGE.is_match(before_units(&masked, at, 80)) {
            continue;
        }
        hits.push((at, c[2].to_string()));
    }
    for c in CDK_WRITE.captures_iter(&masked) {
        hits.push((c.get(0).map_or(0, |m| m.start()), c[2].to_string()));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (at, what) in hits {
        let line = masked[..at].matches('\n').count() + 1;
        if !seen.insert(line) {
            continue;
        }
        let here = lines.get(line - 1).copied().unwrap_or("");
        let above = if line >= 2 {
            lines.get(line - 2).copied().unwrap_or("")
        } else {
            ""
        };
        let near = if ABOVE_COMMENT.is_match(above) {
            format!("{here}\n{above}")
        } else {
            here.to_string()
        };
        let waived = if near.split('\n').any(|l| has_reason(l, &WAIVER)) {
            Waived::Reason
        } else if BARE_WAIVER.is_match(&near) {
            Waived::NoReason
        } else {
            Waived::No
        };
        out.push(Write { line, what, waived });
    }
    out.sort_by_key(|w| w.line);
    out
}

/// `posix.normalize(posix.join(dir, rel))`.
fn join_normalized(dir: &str, rel: &str) -> String {
    let joined = if dir.is_empty() { rel.to_string() } else { format!("{dir}/{rel}") };
    let mut parts: Vec<&str> = Vec::new();
    for p in joined.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|l| *l != "..") {
                    parts.pop();
                } else {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// Whether a component file's template or styles carry the shared style (comments blanked); `read(relative)` reads a
/// `templateUrl`/`styleUrl(s)` file (`Err` names one that exists but cannot be read).
pub fn carries_style(text: &str, read: &dyn Fn(&str) -> Result<Option<String>, String>) -> Result<bool, String> {
    let masked = mask_comments(text);
    if MARKER.is_match(&masked) {
        return Ok(true);
    }
    let mut urls: Vec<String> = URL.captures_iter(&masked).map(|c| c[1].to_string()).collect();
    for m in URLS.captures_iter(&masked) {
        urls.extend(QUOTED.captures_iter(&m[1]).map(|c| c[1].to_string()));
    }
    for u in urls {
        let t = read(&u)?.unwrap_or_default();
        let clean = if u.ends_with(".html") {
            HTML_COMMENT.replace_all(&t, " ").into_owned()
        } else {
            mask_comments(&t)
        };
        if MARKER.is_match(&clean) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// One problem: a line and its message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The 1-based line.
    pub line: usize,
    /// The message.
    pub message: String,
}

/// The problems of one file.
pub fn owned_scroll_problems(text: &str, read: &dyn Fn(&str) -> Result<Option<String>, String>) -> Result<Vec<Problem>, String> {
    let writes: Vec<Write> = scroll_writes(text).into_iter().filter(|w| w.waived != Waived::Reason).collect();
    if writes.is_empty() {
        return Ok(Vec::new());
    }
    let component = COMPONENT.is_match(text);
    let styled = component && carries_style(text, read)?;
    Ok(writes
        .into_iter()
        .filter(|w| w.waived == Waived::NoReason || !styled)
        .map(|w| Problem {
            line: w.line,
            message: if w.waived == Waived::NoReason {
                format!("the `owned-scroll` waiver for this `{}` has no reason", w.what)
            } else if component {
                format!(
                    "writes `{}` but no scroller in this component carries the shared style: the browser may move it by itself (scroll anchoring) and the code reads that as the user's scroll",
                    w.what
                )
            } else {
                format!("writes `{}` outside a component: the scroller it is given is not known to carry the shared style", w.what)
            },
        })
        .collect())
}

/// The check.
pub struct C138;

impl Check for C138 {
    fn id(&self) -> &'static str {
        "C138"
    }

    fn rule(&self) -> u32 {
        40
    }

    fn title(&self) -> &'static str {
        "Scrollers our code positions make no scroll moves of their own"
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "apps/a/src/bad.ts",
                    "@Component({ template: `<div #s></div>` })\nclass A { f(el: HTMLElement) { el.scrollTop = 3; } }\n",
                ),
                (
                    "apps/a/src/good.ts",
                    "@Component({ template: `<div #s pdOwnedScroll></div>` })\nclass A { f(el: HTMLElement) { el.scrollTop = 3; } }\n",
                ),
                (
                    "apps/a/src/bad.spec.ts",
                    "@Component({ template: `<div></div>` })\nclass A { f(el: HTMLElement) { el.scrollTop = 3; } }\n",
                ),
            ],
            expect: vec![("apps/a/src/bad.ts", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut out = Vec::new();
        let mut unread = Vec::new();
        let mut waived: Vec<(String, usize)> = Vec::new();
        let mut probes = 0;
        for file in ctx.files().iter() {
            if !SOURCE.is_match(file) || SKIP.is_match(file) {
                continue;
            }
            probes += 1;
            let Some(text) = ctx.read(file) else {
                unread.push(file.clone());
                continue;
            };
            if !PREFILTER.is_match(&text) {
                continue;
            }
            let dir = file.rfind('/').map_or("", |i| &file[..i]);
            let read = |rel: &str| -> Result<Option<String>, String> {
                let p = join_normalized(dir, rel);
                match ctx.read(&p) {
                    Some(t) => Ok(Some(t.to_string())),
                    None if ctx.exists(&p) => Err(p),
                    None => Ok(None),
                }
            };
            match owned_scroll_problems(&text, &read) {
                Ok(problems) => {
                    for p in problems {
                        out.push(Finding::error("C138", 40, file, p.line, p.message, FIX));
                    }
                }
                Err(p) => unread.push(p),
            }
            waived.extend(
                scroll_writes(&text)
                    .into_iter()
                    .filter(|w| w.waived == Waived::Reason)
                    .map(|w| (file.clone(), w.line)),
            );
        }
        // The reasoned waivers in one warning (as C115 does), so the summary shows them and a reviewer sees where they are.
        if let Some((first, line)) = waived.first() {
            let list: Vec<String> = waived.iter().take(12).map(|(f, l)| format!("{f}:{l}")).collect();
            out.push(Finding::warn(
                "C138",
                40,
                first,
                *line,
                format!(
                    "{} site{} waived by an owned-scroll comment: {}{}",
                    waived.len(),
                    if waived.len() == 1 { "" } else { "s" },
                    list.join(", "),
                    if waived.len() > 12 { ", ..." } else { "" }
                ),
                "Check that each reason still holds when the site changes.",
            ));
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} TypeScript sources read"),
            },
        }
        .unless_unread(&unread)
    }
}
