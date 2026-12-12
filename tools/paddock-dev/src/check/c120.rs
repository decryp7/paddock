//! C120: nothing guesses cargo's build-folder layout (ER-21). "Two folders up from `current_exe()` or `OUT_DIR`" is the profile folder
//! in one cargo layout and a wrong folder in the other; it broke three times (Pitcrew's supervision tests, CI run 8027; Debrief's
//! plugins tests, run 8028; paddock-build). The one reader of both layouts is `paddock_env::cargo_layout`. In Rust and shell under
//! `crates/`, `tools/`, `apps/` and `scripts/`, outside that module, this flags `current_exe()` or `OUT_DIR` followed by two or more
//! parent or `..` hops, and a literal `deps` folder segment. Errors, blocking (mode gate) since its first green run on the real tree, ci.yml run 8869 (cdd4c3d10, 2026-11-24; ER-41).
//!
//! The JavaScript check (`C120-layout-guess.mjs`) was retired with pair P3 (ADR 0022 amendment 2026-11-19); `tests/it/check_c120.rs` holds this one to the answers it recorded. Lines that start with a
//! comment are not read; a justified site carries `// conformance: layout-guess — <reason>` on the line or the line above.
//! A waiver that waives no site is a finding of its own, at the comment ([`unused_waivers`]).

use super::finding::Finding;
use super::inline_waiver::{CommentView, InlineWaiver, Kind};
use super::jsre::{WS, line_at, rx, trim};
use super::mask::mask_rust;
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::sync::LazyLock;

/// The files that read both layouts (this check's own source is left out by the engine: `own_source_is_not_judged`).
const IMPLEMENTATION: [&str; 2] = [
    "crates/paddock-env/src/cargo_layout.rs",
    "crates/paddock-testkit/src/cargo_layout.rs",
];

static SCOPE: LazyLock<Regex> = LazyLock::new(|| rx(r"^(?:crates|tools|apps|scripts)/"));
static VENDORED: LazyLock<Regex> = LazyLock::new(|| rx(r"^apps/[^/]+/vendor/"));
static PREFILTER: LazyLock<Regex> = LazyLock::new(|| rx(r"current_exe|OUT_DIR|deps|layout-guess"));

const START: &str = r"(?:current_exe\s*\(|\bOUT_DIR\b)";

/// A `deps` path segment: in the middle (`/deps/`) or at the end of a path (`/deps"`, `/deps` at the end of a line).
const DEPS: &str = r#"[/\\]deps(?:[/\\]|["'`)\r\n]|$)"#;

/// The Rust patterns, in the order of the JavaScript's `RUST_PATTERNS` (the order breaks ties at one position).
static RUST_PATTERNS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    vec![
        (
            rx(&format!(r"{START}[^;]*?\.parent\s*\([^;]*?\.parent\s*\(")),
            "reaches the profile folder by two or more `.parent()` hops from `current_exe()` or `OUT_DIR`",
        ),
        (
            rx(&format!(
                r"{START}[^;]*?\.ancestors\s*\(\)[^;]*?\.nth\s*\(\s*(?:[2-9]|[1-9][0-9]+)\s*\)"
            )),
            "reaches the profile folder by `.ancestors().nth(n)` with n of 2 or more from `current_exe()` or `OUT_DIR`",
        ),
        (
            rx(&format!(r#"{START}[^;]*?(?:"\.\.[/\\]+\.\."|"\.\."[^;]*?"\.\.")"#)),
            "reaches the profile folder by two or more `..` hops from `current_exe()` or `OUT_DIR`",
        ),
        (
            rx(&format!(r#"{DEPS}|\.(?:join|push)\s*\(\s*"deps"\s*\)"#)),
            "names the `deps` folder of a build folder",
        ),
    ]
});
static SHELL_PATTERNS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    vec![
        (
            rx(r"\bOUT_DIR\b[^\n]*?(?:\.\.[/\\]+\.\.|dirname[^\n]*dirname)|dirname[^\n]*dirname[^\n]*\bOUT_DIR\b"),
            "reaches the profile folder by two or more hops from `OUT_DIR`",
        ),
        (rx(DEPS), "names the `deps` folder of a build folder"),
    ]
});
/// The token (up to the last white space or quote) before a hit on its line; a URL or a `node_modules/` path is not a layout.
static TOKEN_TAIL: LazyLock<Regex> = LazyLock::new(|| rx(&format!("[^{WS}\"'`]*$")));
static NOT_A_LAYOUT: LazyLock<Regex> = LazyLock::new(|| rx(r"https?://|node_modules[/\\]"));
static TRAILING_SLASHES: LazyLock<Regex> = LazyLock::new(|| rx(r"\s//[^\n]*$"));
static TRAILING_HASH: LazyLock<Regex> = LazyLock::new(|| rx(r"\s#[^\n]*$"));

static TEST_MODULE: LazyLock<Regex> = LazyLock::new(|| rx(r"#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*mod\s+\w+\s*\{"));
static UNDER_TESTS: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|/)tests/"));

/// The 1-based `(first, last)` line ranges of the `#[cfg(test)] mod name { ... }` blocks of a Rust source. Only that plain form counts:
/// `#[cfg(all(test, ...))]` and an out-of-line `mod tests;` (its own file, not under `tests/`) are not recognised, so their sites stay
/// reported (fail-safe).
pub fn test_module_lines(text: &str) -> Vec<(usize, usize)> {
    let masked = mask_rust(text);
    let bytes = masked.as_bytes();
    let mut ranges = Vec::new();
    for m in TEST_MODULE.find_iter(&masked) {
        let mut depth = 0usize;
        let mut end = bytes.len().saturating_sub(1);
        for (i, b) in bytes.iter().enumerate().skip(m.end() - 1) {
            if *b == b'{' {
                depth += 1;
            } else if *b == b'}' {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    end = i;
                    break;
                }
            }
        }
        ranges.push((line_at(&masked, m.start()), line_at(&masked, end)));
    }
    ranges
}

/// One layout guess in a source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guess {
    /// The 1-based line.
    pub line: usize,
    /// What it does, in a sentence.
    pub what: &'static str,
    /// The waiver comment: the site's, else the file's (`file-layout-guess`), else a bare site comment.
    pub waived: InlineWaiver,
}

/// `text` with the lines that start with `prefix` (after white space) emptied and a trailing comment (white space, then `prefix`) cut
/// off; the line count stays.
pub fn without_comment_lines(text: &str, prefix: &str) -> String {
    let trailing = if prefix == "#" { &TRAILING_HASH } else { &TRAILING_SLASHES };
    text.split('\n')
        .map(|l| {
            if trim(l).starts_with(prefix) {
                String::new()
            } else {
                trailing.replace(l, "").into_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The layout guesses in one source; `shell` picks the pattern set.
pub fn layout_guesses(text: &str, shell: bool, file: &str) -> Vec<Guess> {
    let code = without_comment_lines(text, if shell { "#" } else { "//" });
    let patterns = if shell { &SHELL_PATTERNS } else { &RUST_PATTERNS };
    let mut hits: Vec<(usize, usize, &'static str)> = Vec::new();
    for (order, (re, what)) in patterns.iter().enumerate() {
        for m in re.find_iter(&code) {
            hits.push((m.start(), order, what));
        }
    }
    hits.sort_by_key(|h| (h.0, h.1));
    let view = CommentView::of(text, if shell { Kind::Shell } else { Kind::Rust });
    let file_waiver = view.file("file-layout-guess");
    let under_tests = UNDER_TESTS.is_match(file);
    let test_lines = if matches!(file_waiver, InlineWaiver::Reason(_)) && !shell && !under_tests {
        test_module_lines(text)
    } else {
        Vec::new()
    };
    let file_waives = |line: usize| under_tests || test_lines.iter().any(|&(a, b)| line >= a && line <= b);
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for (index, _, what) in hits {
        let line_start = code[..index].rfind('\n').map_or(0, |p| p + 1);
        if TOKEN_TAIL
            .find(&code[line_start..index])
            .is_some_and(|t| NOT_A_LAYOUT.is_match(t.as_str()))
        {
            continue;
        }
        let line = line_at(&code, index);
        if !seen.insert(line) {
            continue;
        }
        let waived = match (view.waiver(line, "layout-guess"), &file_waiver) {
            (site @ InlineWaiver::Reason(_), _) => site,
            (_, file @ InlineWaiver::Reason(_)) if file_waives(line) => file.clone(),
            (site, _) => site,
        };
        out.push(Guess { line, what, waived });
    }
    out
}

/// The 1-based lines of the waiver comments in one source that waive no guess: unused site waivers and unused file waivers
/// (ESLint's `--report-unused-disable-directives`). A waiver outlives the code it was for otherwise, and would silently waive a new
/// guess written under it.
pub fn unused_waivers(text: &str, shell: bool, file: &str) -> Vec<usize> {
    if !text.contains("layout-guess") {
        return Vec::new();
    }
    let view = CommentView::of(text, if shell { Kind::Shell } else { Kind::Rust });
    let file_marker = view.reasoned_lines("file-layout-guess").first().copied();
    let mut used = std::collections::BTreeSet::new();
    for g in layout_guesses(text, shell, file) {
        if let Some(site) = view.waiver_line(g.line, "layout-guess") {
            used.insert(site);
        } else if let (InlineWaiver::Reason(_), Some(m)) = (&g.waived, file_marker) {
            used.insert(m);
        }
    }
    let mut out: Vec<usize> = view
        .reasoned_lines("layout-guess")
        .into_iter()
        .chain(view.reasoned_lines("file-layout-guess"))
        .filter(|n| !used.contains(n))
        .collect();
    out.sort_unstable();
    out
}

/// The check.
pub struct C120;

impl Check for C120 {
    fn id(&self) -> &'static str {
        "C120"
    }

    /// Its source names the patterns it reports, so the engine does not judge that file (instead of a private list entry).
    fn own_source_is_not_judged(&self) -> bool {
        true
    }

    fn rule(&self) -> u32 {
        40
    }

    fn mode(&self) -> super::Mode {
        super::Mode::Gate
    }

    fn title(&self) -> &'static str {
        "No guessing of the cargo build-folder layout"
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "crates/c/src/bad.rs",
                    "fn a() {\n    let d = std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().to_path_buf();\n}\n",
                ),
                (
                    "crates/c/src/good.rs",
                    "fn a() {\n    let d = paddock_env::cargo_layout::profile_dir_of_exe(&std::env::current_exe().unwrap());\n}\n// current_exe().parent().parent()\n",
                ),
                (
                    "crates/paddock-env/src/cargo_layout.rs",
                    "fn a() {\n    let d = std::env::current_exe().unwrap().parent().unwrap().parent().unwrap();\n}\n",
                ),
            ],
            expect: vec![("crates/c/src/bad.rs", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let fix = "Use `paddock_env::cargo_layout` (`paddock_testkit::cargo_layout` in tests), which reads both cargo layouts and returns `None` for any other. A justified case carries `// conformance: layout-guess — <reason>`.";
        let mut findings = Vec::new();
        let mut probes = 0;
        let mut completed = true;
        for f in ctx.files().iter() {
            let shell = f.ends_with(".sh");
            if (!shell && !f.ends_with(".rs")) || !SCOPE.is_match(f) || VENDORED.is_match(f) || IMPLEMENTATION.contains(&f.as_str()) {
                continue;
            }
            let Some(text) = ctx.read(f) else {
                completed = false;
                continue;
            };
            if text.is_empty() {
                continue;
            }
            probes += 1;
            if !PREFILTER.is_match(&text) {
                continue;
            }
            for g in layout_guesses(&text, shell, f) {
                let site = Finding::error(
                    "C120",
                    40,
                    f,
                    g.line,
                    format!("{}: right in one cargo layout, a wrong folder in the other", g.what),
                    fix,
                );
                findings.push(g.waived.apply(site, || {
                    Finding::error(
                        "C120",
                        40,
                        f,
                        g.line,
                        "the layout-guess waiver gives no reason",
                        "Write `// conformance: layout-guess — <why this cannot be the other cargo layout>`.",
                    )
                }));
            }
            for line in unused_waivers(&text, shell, f) {
                findings.push(Finding::error(
                    "C120",
                    40,
                    f,
                    line,
                    "this layout-guess waiver waives no site: the guess it was for is gone or moved",
                    "Remove the comment, or move it to the line it is for; an unused waiver would waive a new guess written under it.",
                ));
            }
        }
        let has_src = ctx.tree_files().iter().any(|f| f.ends_with(".rs") || f.ends_with(".sh"));
        CheckOutput {
            findings,
            probes,
            completed,
            precondition: Precondition {
                met: has_src,
                detail: "the tree has a .rs or .sh file".into(),
            },
        }
    }
}
