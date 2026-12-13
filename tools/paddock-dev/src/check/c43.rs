//! C43: a sticky table header stays above its rows (rule 40; the user's report of 2026-10-28, "the cell will cover the header when
//! scrolling", ADR 0027). In component styles and stylesheets (`.ts`, `.scss`, `.css` under `src/` or `projects/`), a rule that makes an
//! element stick to the top or the bottom (`position: sticky` with `top`, `bottom`, `inset-block-*`, or an `inset`/`inset-block`
//! shorthand with a side that is not `auto`) is a header or footer row: it must set a z-index of at least the header level, 3
//! (`--pd-z-table-header`). Without one (or with `auto` or 0) it paints in tree order with the rows, and any later cell that is
//! positioned or makes a stacking context (opacity below 1 on hover actions, `position: relative` on a badge, a transform) paints over
//! it. A column's header cell (sticky both ways) needs the corner level, 4 (`--pd-z-table-corner`), and a sticky column (`left`,
//! `right`, `inset-inline-*`) must sit below the app's lowest header: the later cell wins a tie. A sticky element that is not a table
//! row (a side panel, an action bar that is not a table's) waives with `/* conformance: not-a-header */` in the rule. Specs are skipped.
//! A stylesheet that cannot be read is not measured (ER-33).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C43-sticky-headers.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c43-*.json` and `tests/it/check_c43.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::{is_js_space, rx};
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;

static SOURCE: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)(src|projects)/.*\.(ts|scss|css)$"));
static SKIP: LazyLock<Regex> = LazyLock::new(|| rx(r"\.spec\.ts$|\.test\.ts$|(^|/)(e2e|node_modules|dist)/"));
static WAIVER: LazyLock<Regex> = LazyLock::new(|| rx(r"conformance:\s*not-a-header"));
static STICKY: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)position\s*:\s*sticky"));
static INTERPOLATION: LazyLock<Regex> = LazyLock::new(|| rx(r"\$\{[^{}]*\}"));
/// JavaScript's `/\/\*[\s\S]*?\*\//g`.
static COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(r"(?s)/\*.*?\*/"));
static SPACES: LazyLock<Regex> = LazyLock::new(|| rx(r"\s+"));
static IMPORTANT: LazyLock<Regex> = LazyLock::new(|| rx(r"\s*!important$"));
static INTEGER: LazyLock<Regex> = LazyLock::new(|| rx(r"^-?\d+$"));
static VAR: LazyLock<Regex> = LazyLock::new(|| rx(r"^var\(\s*(--[\w-]+)"));
static APP_GROUP: LazyLock<Regex> = LazyLock::new(|| rx(r"^apps/[^/]+/"));
static UI_GROUP: LazyLock<Regex> = LazyLock::new(|| rx(r"^ui/projects/[^/]+/[^/]+/"));
const PROPS: [&str; 13] = [
    "z-index",
    "inset",
    "inset-block",
    "inset-inline",
    "top",
    "bottom",
    "left",
    "right",
    "inset-block-start",
    "inset-block-end",
    "inset-inline-start",
    "inset-inline-end",
    "position",
];
static DECL: LazyLock<HashMap<&'static str, Regex>> = LazyLock::new(|| {
    PROPS
        .iter()
        .map(|p| (*p, rx(&format!(r"(?i)(?:^|[;{{\s]){p}\s*:\s*([^;}}]+)"))))
        .collect()
});
const FIX: &str = "Give a header or footer row `z-index: var(--pd-z-table-header)` (3; an app without the --pd tokens writes the number), a sticky column's header cell `var(--pd-z-table-corner)` (4), sticky columns `var(--pd-z-table-sticky-column)` (2), and an opaque background; mark a sticky element that is not a table row with `/* conformance: not-a-header */`.";

/// One CSS declaration block: its selector, its own text without its nested blocks (SCSS), and the 1-based line of its `{`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// The selector (white space collapsed, the last 120 characters).
    pub selector: String,
    /// The block's own text.
    pub body: String,
    /// The line of its `{`.
    pub line: usize,
}

fn trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// The CSS declaration blocks of a file, in the order they close. Template interpolations (`${HEADER_H}px`) count as a value; braces
/// and semicolons inside comments do not count (the comment itself stays, for the waiver). Braces of TypeScript code make blocks of
/// their own, which never stick.
pub fn css_blocks(source: &str) -> Vec<Block> {
    let text = INTERPOLATION.replace_all(source, |m: &regex::Captures| {
        let n: usize = m[0].chars().map(char::len_utf16).sum();
        format!("0{}", " ".repeat(n.saturating_sub(1)))
    });
    let text = COMMENT.replace_all(&text, |m: &regex::Captures| m[0].replace(['{', '}', ';'], " "));
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut stack: Vec<Block> = Vec::new();
    let mut seg = 0;
    let mut line = 1;
    for (i, &c) in chars.iter().enumerate() {
        if c == '{' {
            let chunk: String = chars[seg..i].iter().collect();
            // A selector starts after the last declaration (`;`) or the backtick that opens a component's styles.
            let cut = match (chunk.rfind(';'), chunk.rfind('`')) {
                (None, None) => 0,
                (a, b) => a.max(b).map_or(0, |p| p + 1),
            };
            if let Some(top) = stack.last_mut() {
                top.body.push_str(&chunk[..cut]);
            }
            let selector = COMMENT.replace_all(&chunk[cut..], "");
            let selector = SPACES.replace_all(&selector, " ");
            let selector: Vec<char> = trim(&selector).chars().collect();
            stack.push(Block {
                selector: selector[selector.len().saturating_sub(120)..].iter().collect(),
                line,
                body: String::new(),
            });
            seg = i + 1;
        } else if c == '}' {
            if let Some(mut block) = stack.pop() {
                block.body.extend(&chars[seg..i]);
                out.push(block);
            }
            seg = i + 1;
        } else if c == '\n' {
            line += 1;
        }
    }
    out
}

/// The value of property `prop` in a block's body, `!important` dropped.
fn decl(body: &str, prop: &str) -> Option<String> {
    let c = DECL.get(prop)?.captures(body)?;
    Some(IMPORTANT.replace(trim(&c[1]), "").into_owned())
}

/// The sides of a box shorthand (`inset: 0 auto`): `[top, right, bottom, left]` (n = 4) or `[start, end]` (n = 2).
fn sides(value: &str, n: usize) -> Vec<Option<String>> {
    let v: Vec<String> = value
        .split(|c: char| is_js_space(c))
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let at = |i: usize| v.get(i).cloned();
    if n == 4 {
        vec![at(0), at(1).or(at(0)), at(2).or(at(0)), at(3).or(at(1)).or(at(0))]
    } else {
        vec![at(0), at(1).or(at(0))]
    }
}

fn set(v: &Option<String>) -> bool {
    v.as_deref().is_some_and(|v| v != "auto")
}

/// The edges a sticky element sticks to: `(block, inline)`: top or bottom (a header or footer row), left or right (a column).
pub fn sticky_edges(body: &str) -> Option<(bool, bool)> {
    if !STICKY.is_match(body) {
        return None;
    }
    let inset = decl(body, "inset").map(|v| sides(&v, 4)).unwrap_or_else(|| vec![None; 4]);
    let mut block = vec![
        decl(body, "top"),
        decl(body, "bottom"),
        decl(body, "inset-block-start"),
        decl(body, "inset-block-end"),
        inset[0].clone(),
        inset[2].clone(),
    ];
    block.extend(decl(body, "inset-block").map(|v| sides(&v, 2)).unwrap_or_default());
    let mut inline = vec![
        decl(body, "left"),
        decl(body, "right"),
        decl(body, "inset-inline-start"),
        decl(body, "inset-inline-end"),
        inset[1].clone(),
        inset[3].clone(),
    ];
    inline.extend(decl(body, "inset-inline").map(|v| sides(&v, 2)).unwrap_or_default());
    let (b, i) = (block.iter().any(set), inline.iter().any(set));
    (b || i).then_some((b, i))
}

/// What a sticky block is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A header or footer row (sticks top or bottom).
    Edge,
    /// A column (sticks left or right).
    Side,
    /// A column's header cell (both).
    Corner,
}

/// What a declaration block makes sticky, or `None`.
pub fn sticky_kind(body: &str) -> Option<Kind> {
    let (block, inline) = sticky_edges(body)?;
    Some(match (block, inline) {
        (true, true) => Kind::Corner,
        (true, false) => Kind::Edge,
        _ => Kind::Side,
    })
}

const HEADER: i64 = 3;
const CORNER: i64 = 4;

/// A z-index as a number: an integer, or a ladder token (`_tokens.scss`); `None` when it is not set or cannot be compared.
pub fn z_value(z: Option<&str>) -> Option<i64> {
    let z = z?;
    if INTEGER.is_match(z) {
        return z.parse::<i64>().ok();
    }
    let v = VAR.captures(z)?;
    match &v[1] {
        "--pd-z-table-row-action" => Some(1),
        "--pd-z-table-sticky-column" => Some(2),
        "--pd-z-table-header" => Some(HEADER),
        "--pd-z-table-corner" => Some(CORNER),
        "--pd-z-sticky" => Some(10),
        _ => None,
    }
}

/// One sticky rule: its line, selector and declared z-index.
#[derive(Clone, Debug)]
struct Rule {
    line: usize,
    selector: String,
    z: Option<String>,
}

struct Rules {
    file: String,
    headers: Vec<Rule>,
    corners: Vec<Rule>,
    columns: Vec<Rule>,
}

fn sticky_rules(file: &str, text: &str) -> Rules {
    let blocks: Vec<Block> = css_blocks(text).into_iter().filter(|b| !WAIVER.is_match(&b.body)).collect();
    let pick = |kind: Kind| {
        blocks
            .iter()
            .filter(|b| sticky_kind(&b.body) == Some(kind))
            .map(|b| Rule {
                line: b.line,
                selector: b.selector.clone(),
                z: decl(&b.body, "z-index"),
            })
            .collect()
    };
    Rules {
        file: file.to_string(),
        headers: pick(Kind::Edge),
        corners: pick(Kind::Corner),
        columns: pick(Kind::Side),
    }
}

/// One problem: a file, a line and its message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The file.
    pub file: String,
    /// The 1-based line.
    pub line: usize,
    /// The message.
    pub message: String,
}

/// The problems of a group of files (one app, or one entry point of the shared UI): `(file, text)` pairs. A header or footer row needs
/// a z-index of at least the header level, a column's header cell at least the corner level, and every sticky column must sit below
/// the lowest header of the group (a header and its columns are often styled in different files).
pub fn sticky_problems(files: &[(String, String)]) -> Vec<Problem> {
    let rules: Vec<Rules> = files.iter().map(|(f, t)| sticky_rules(f, t)).collect();
    let mut out = Vec::new();
    let at_least = |out: &mut Vec<Problem>, file: &str, h: &Rule, min: i64, what: &str, token: &str| {
        let message = match (&h.z, z_value(h.z.as_deref())) {
            (None, _) => format!(
                "`{}` is a sticky {what} without a z-index: later positioned cells paint over it",
                h.selector
            ),
            (Some(z), None) => {
                format!(
                    "`{}` is a sticky {what} with z-index {z}, which is not a number or a ladder token: use {token} ({min})",
                    h.selector
                )
            }
            (Some(_), Some(z)) if z < min => {
                format!(
                    "`{}` is a sticky {what} at z-index {z}, below {token} ({min}): a cell or column at its level paints over it",
                    h.selector
                )
            }
            _ => return,
        };
        out.push(Problem {
            file: file.to_string(),
            line: h.line,
            message,
        });
    };
    for r in &rules {
        for h in &r.headers {
            at_least(&mut out, &r.file, h, HEADER, "header or footer row", "`--pd-z-table-header`");
        }
        for c in &r.corners {
            at_least(
                &mut out,
                &r.file,
                c,
                CORNER,
                "header cell of a sticky column",
                "`--pd-z-table-corner`",
            );
        }
    }
    let header_zs: Vec<i64> = rules
        .iter()
        .flat_map(|r| r.headers.iter().filter_map(|h| z_value(h.z.as_deref())))
        .collect();
    if let Some(lowest) = header_zs.iter().min().copied() {
        for r in &rules {
            for c in &r.columns {
                if let Some(z) = z_value(c.z.as_deref())
                    && z >= lowest
                {
                    out.push(Problem {
                        file: r.file.clone(),
                        line: c.line,
                        message: format!(
                            "the sticky column `{}` has z-index {z}, not below the lowest header's {lowest}: its cells paint over the header",
                            c.selector
                        ),
                    });
                }
            }
        }
    }
    out
}

/// The group a file belongs to: its app (`apps/<app>/`), or one entry point of a shared package (`ui/projects/<pkg>/<entry>/`), or the
/// repository.
fn group_of(f: &str) -> String {
    APP_GROUP
        .find(f)
        .or_else(|| UI_GROUP.find(f))
        .map_or(String::new(), |m| m.as_str().to_string())
}

/// The check.
pub struct C43;

impl Check for C43 {
    fn id(&self) -> &'static str {
        "C43"
    }

    fn rule(&self) -> u32 {
        40
    }

    fn title(&self) -> &'static str {
        "sticky table headers stay above their rows"
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                ("apps/a/src/bad.scss", "th {\n  position: sticky;\n  top: 0;\n}\n"),
                ("apps/a/src/good.scss", "th {\n  position: sticky;\n  top: 0;\n  z-index: 3;\n}\n"),
                ("apps/a/src/x.spec.ts", "const s = `th { position: sticky; top: 0; }`;\n"),
            ],
            expect: vec![("apps/a/src/bad.scss", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut groups: Vec<(String, Vec<(String, String)>)> = Vec::new();
        let mut unread = Vec::new();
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
            if !STICKY.is_match(&text) {
                continue;
            }
            let g = group_of(file);
            match groups.iter_mut().find(|(k, _)| *k == g) {
                Some((_, v)) => v.push((file.clone(), text.to_string())),
                None => groups.push((g, vec![(file.clone(), text.to_string())])),
            }
        }
        let findings = groups
            .iter()
            .flat_map(|(_, files)| sticky_problems(files))
            .map(|p| Finding::error("C43", 40, &p.file, p.line, p.message, FIX))
            .collect();
        CheckOutput {
            findings,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} stylesheets and component sources read"),
            },
        }
        .unless_unread(&unread)
    }
}
